import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto";
import { chmodSync, closeSync, constants, fstatSync, linkSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";

const ENTRY_TYPE = "obfuscate-map";
const MANUAL_MARK = /(?<!!)!([^!\s]+)!(?!!)/g;
const PLACEHOLDER = /\{\{([A-Z]+(?:_[A-Z]+)*)_(\d+)\}\}/g;
const PLACEHOLDER_ID = new RegExp(`^${PLACEHOLDER.source}$`);
const SECRET_FIELD = /^(?:password|passwd|pwd|secret|(?:access[_-]?|refresh[_-]?|id[_-]?)?token|api[_-]?key|access[_-]?key(?:[_-]?id)?|(?:secret|private)[_-]?key|client[_-]?secret|authorization)$/i;
const TEXT_SECRET = /(?<=(?:password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key(?:[_-]?id)?|secret[_-]?key|client[_-]?secret)["']?\s*[:=]\s*["']?)[^\s"'`{},;]{8,}/gi;
const SERVER_CREDENTIAL = /(?<![\w.-])((?:(?:[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?)\.)+[a-z]{2,63}|(?:\d{1,3}\.){3}\d{1,3}):([1-9]\d{0,4})[ \t]+([a-z\d._-]+)\/([^\s"'`{}]+)/gi;
const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const ID_WEIGHTS = [7, 9, 10, 5, 8, 4, 2, 1, 6, 3, 7, 9, 10, 5, 8, 4, 2];
// 校验位过滤掉大部分误报的 18 位数字（订单号、时间戳等）
const validIdCard = (id: string) =>
  "10X98765432"[ID_WEIGHTS.reduce((sum, w, i) => sum + w * Number(id[i]), 0) % 11] === id[17].toUpperCase();

// 先匹配整枚令牌，防止其中的数字段被短规则拆开。
export const RULES: { type: string; re: RegExp; valid?: (s: string) => boolean }[] = [
  { type: "PRIVATE_KEY", re: /-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]+?-----END [A-Z ]*PRIVATE KEY-----/g },
  // 保留通用 sk- 识别，也覆盖 sk-ant-oat01- 等子型。
  { type: "SK", re: /\bsk-[\w-]{16,}/g },
  { type: "AK", re: /\b(?:AKIA|ASIA)[A-Z0-9]{16}\b|\bLTAI[A-Za-z0-9]{12,30}\b|\bAKID[A-Za-z0-9]{13,40}\b/g },
  { type: "TOKEN", re: /\b(?:apikey_[\w-]{20,}|github_pat_\w{20,}|gh[pousr]_[A-Za-z0-9]{20,})(?!\w)/g },
  { type: "TOKEN", re: /(?<![\w.-])eyJ[\w-]{1,1021}\.[\w-]{2,8192}\.[\w-]{2,1024}(?![\w-]|\.[\w-])/g },
  { type: "IDCARD", re: /(?<![0-9Xx])[1-9]\d{16}[0-9Xx](?![0-9Xx])/g, valid: validIdCard },
  { type: "PHONE", re: /(?<!\d)1[3-9]\d{9}(?!\d)/g },
  { type: "SECRET", re: TEXT_SECRET },
];

function loadKey(create: boolean): Buffer {
  const dir = join(homedir(), ".pi", "agent");
  const path = join(dir, "obfuscate.key");
  const flags = constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK;
  let fd: number;
  try {
    fd = openSync(path, flags);
  } catch (err) {
    if (!create || (err as NodeJS.ErrnoException).code !== "ENOENT") throw err;
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    const tmp = mkdtempSync(join(dir, ".obfuscate-"));
    try {
      const candidate = join(tmp, "key");
      writeFileSync(candidate, randomBytes(32).toString("hex"), { flag: "wx", mode: 0o600 });
      chmodSync(candidate, 0o600);
      // 只发布写完的文件；竞争失败者读取赢家的 key，不覆盖任何已有文件。
      try {
        linkSync(candidate, path);
      } catch (err) {
        if ((err as NodeJS.ErrnoException).code !== "EEXIST") throw err;
      }
    } finally {
      rmSync(tmp, { force: true, recursive: true });
    }
    fd = openSync(path, flags);
  }
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || (stat.mode & 0o777) !== 0o600 || stat.size !== 64) throw new Error("Invalid obfuscation key file");
    const hex = readFileSync(fd, "utf8");
    if (!/^[0-9a-f]{64}$/i.test(hex)) throw new Error("Invalid obfuscation key format");
    return Buffer.from(hex, "hex");
  } finally {
    closeSync(fd);
  }
}

export function createObfuscator() {
  const toPlaceholder = new Map<string, string>();
  const toValue = new Map<string, string>();
  const counters = new Map<string, bigint>();

  const reserve = (placeholder: string) => {
    const m = PLACEHOLDER_ID.exec(placeholder);
    if (!m) return false;
    const n = BigInt(m[2]);
    if (n > (counters.get(m[1]) ?? 0n)) counters.set(m[1], n);
    return true;
  };

  const add = (placeholder: string, value: string) => {
    if (!reserve(placeholder) || toValue.has(placeholder)) return;
    toPlaceholder.set(value, placeholder);
    toValue.set(placeholder, value);
  };

  const mask = (text: string, manual = false, secretField = false) => {
    const added: [string, string][] = [];
    const placeholderOf = (type: string, value: string) => {
      if (PLACEHOLDER_ID.test(value)) return value;
      let placeholder = toPlaceholder.get(value);
      if (!placeholder) {
        const n = (counters.get(type) ?? 0n) + 1n;
        placeholder = `{{${type}_${n}}}`;
        add(placeholder, value);
        added.push([placeholder, value]);
      }
      return placeholder;
    };
    if (secretField) {
      let masked = "";
      let end = 0;
      for (const match of text.matchAll(PLACEHOLDER)) {
        const prefix = text.slice(end, match.index);
        masked += (prefix.trim() && !/^(?:Bearer|Basic)\s+$/i.test(prefix) ? placeholderOf("SECRET", prefix) : prefix) + match[0];
        end = match.index + match[0].length;
      }
      const tail = text.slice(end);
      return { text: masked + (tail.trim() ? placeholderOf("SECRET", tail) : tail), added };
    }
    // 手动标记最先处理，标记符 ! 一并去掉；不允许空白，避免把普通句子里的两个感叹号当成标记
    let out = manual ? text.replace(MANUAL_MARK, (_m, value: string) => placeholderOf("MANUAL", value)) : text;
    // 按字段保留连接结构，让模型能把同一组凭据重组为 ssh 等命令
    out = out.replace(SERVER_CREDENTIAL, (match, host: string, port: string, username: string, password: string) => {
      if (Number(port) > 65535) return match;
      return `${placeholderOf("HOST", host)}:${placeholderOf("PORT", port)} ${placeholderOf("USERNAME", username)}/${placeholderOf("PASSWORD", password)}`;
    });
    // 在原文上合并重叠命中，避免已知值和新令牌互相截断。
    const matches: { start: number; value: string; type: string }[] = [];
    const collect = (re: RegExp, type: string, valid?: (s: string) => boolean) => {
      for (const match of out.matchAll(new RegExp(`${PLACEHOLDER.source}|${re.source}`, re.flags))) {
        if (!PLACEHOLDER_ID.test(match[0]) && (!valid || valid(match[0]))) {
          matches.push({ start: match.index, value: match[0], type });
        }
      }
    };
    for (const rule of RULES) {
      if (rule.re !== TEXT_SECRET) collect(rule.re, rule.type, rule.valid);
    }
    for (const [value, placeholder] of toPlaceholder) {
      if (!value || !out.includes(value)) continue;
      let pattern = escapeRegExp(value);
      if (placeholder.startsWith("{{PORT_")) pattern = `(?<!\\d)${pattern}(?!\\d)`;
      else if (placeholder.startsWith("{{USERNAME_") || placeholder.startsWith("{{PASSWORD_")) {
        pattern = `(?<!\\w)${pattern}(?!\\w)`;
      }
      collect(new RegExp(pattern, "g"), placeholder.slice(2, placeholder.lastIndexOf("_")));
    }
    matches.sort((a, b) => a.start - b.start || b.value.length - a.value.length);
    let masked = "";
    let end = 0;
    for (let i = 0; i < matches.length; i++) {
      const { start, value, type } = matches[i];
      masked += out.slice(end, start);
      end = start + value.length;
      while (i + 1 < matches.length && matches[i + 1].start < end) {
        const next = matches[++i];
        end = Math.max(end, next.start + next.value.length);
      }
      masked += placeholderOf(type, out.slice(start, end));
    }
    return { text: (masked + out.slice(end)).replace(TEXT_SECRET, (value) => placeholderOf("SECRET", value)), added };
  };

  const unmask = (text: string) => text.replace(PLACEHOLDER, (ph) => toValue.get(ph) ?? ph);

  const reset = () => {
    toPlaceholder.clear();
    toValue.clear();
    counters.clear();
  };

  return { mask, unmask, add, reserve, reset, entries: () => [...toValue.entries()] };
}

function rewriteStrings<T>(value: T, rewrite: (s: string, key?: string) => string, key?: string): T {
  if (typeof value === "string") return rewrite(value, key) as T;
  if (Array.isArray(value)) return value.map((item) => rewriteStrings(item, rewrite, key)) as T;
  if (value && typeof value === "object" && [Object.prototype, null].includes(Object.getPrototypeOf(value))) {
    return Object.fromEntries(Object.entries(value).map(([name, item]) => [name, rewriteStrings(item, rewrite, name)])) as T;
  }
  return value;
}

export default function (pi: ExtensionAPI) {
  const ob = createObfuscator();
  let enabled = true;
  let key: Buffer | null | undefined;
  let warned = false;

  const commit = (added: [string, string][], ctx: ExtensionContext, source: string) => {
    if (added.length === 0) return;
    if (key === undefined) {
      try {
        key = loadKey(true);
      } catch {
        key = null;
      }
    }
    try {
      const encryptionKey = key;
      if (!encryptionKey) throw new Error("Obfuscation key unavailable");
      const pairs = added.map(([ph, value]) => {
        const iv = randomBytes(12);
        const cipher = createCipheriv("aes-256-gcm", encryptionKey, iv);
        cipher.setAAD(Buffer.from(ph));
        const ciphertext = Buffer.concat([cipher.update(JSON.stringify(value), "utf8"), cipher.final()]);
        return [ph, Buffer.concat([iv, cipher.getAuthTag(), ciphertext]).toString("base64")];
      });
      pi.appendEntry(ENTRY_TYPE, { version: 2, pairs });
    } catch {
      if (ctx.hasUI && !warned) ctx.ui.notify("混淆映射未能加密保存；本次运行仍可还原新值，重启后可能无法还原。", "warning");
      warned = true;
      return;
    }
    if (ctx.hasUI) {
      const counts = new Map<string, number>();
      for (const [ph] of added) {
        const type = ph.slice(2, ph.lastIndexOf("_"));
        counts.set(type, (counts.get(type) ?? 0) + 1);
      }
      ctx.ui.notify(`已混淆${source}中的 ${[...counts].map(([t, n]) => `${t}×${n}`).join("、")}`, "info");
    }
  };

  pi.on("session_start", (_event, ctx) => {
    ob.reset();
    key = undefined;
    warned = false;
    let unreadable = false;
    // 持久化失败也可能留下占位符；恢复所有分支时不能把旧编号分给新值。
    for (const entry of ctx.sessionManager.getEntries()) {
      if (entry.type === "message") {
        for (const [ph] of JSON.stringify(entry.message.content ?? "").matchAll(PLACEHOLDER)) ob.reserve(ph);
      }
      if (entry.type !== "custom" || entry.customType !== ENTRY_TYPE) continue;
      const data = entry.data as { version?: unknown; pairs?: unknown } | undefined;
      if (data?.version === 2 && key === undefined) {
        try {
          key = loadKey(false);
        } catch {
          key = null;
        }
      }
      if (!Array.isArray(data?.pairs)) continue;
      for (const pair of data.pairs) {
        if (!Array.isArray(pair) || typeof pair[0] !== "string" || !ob.reserve(pair[0])) continue;
        const [ph, value] = pair;
        if (typeof value !== "string") continue;
        if (data.version === undefined) ob.add(ph, value);
        else if (data.version === 2) {
          try {
            const raw = Buffer.from(value, "base64");
            if (!key || raw.length <= 28 || raw.toString("base64") !== value) {
              unreadable = true;
              continue;
            }
            const decipher = createDecipheriv("aes-256-gcm", key, raw.subarray(0, 12), { authTagLength: 16 });
            decipher.setAAD(Buffer.from(ph));
            decipher.setAuthTag(raw.subarray(12, 28));
            const restored: unknown = JSON.parse(Buffer.concat([decipher.update(raw.subarray(28)), decipher.final()]).toString("utf8"));
            if (typeof restored === "string") ob.add(ph, restored);
            else unreadable = true;
          } catch {
            unreadable = true;
          }
        }
      }
    }
    if (ctx.hasUI && unreadable) ctx.ui.notify("部分混淆映射无法解密；对应占位符不会被还原。", "warning");
  });

  const redact = () => {
    const added: [string, string][] = [];
    let changed = false;
    return {
      added,
      get changed() { return changed; },
      text(s: string, key?: string) {
        const result = ob.mask(s, false, key !== undefined && SECRET_FIELD.test(key));
        added.push(...result.added);
        if (result.text !== s) changed = true;
        return result.text;
      },
    };
  };

  pi.on("input", (event, ctx) => {
    if (!enabled) return { action: "continue" };
    const { text, added } = ob.mask(event.text, true);
    if (added.length === 0 && text === event.text) return { action: "continue" };
    commit(added, ctx, "输入");
    return { action: "transform", text, images: event.images };
  });

  pi.on("message_end", (event, ctx) => {
    if (!enabled || event.message.role !== "assistant") return;
    // Pi 在通知最终消息和落盘前应用替换，工具预检随后使用同一条已脱敏消息。
    const masked = redact();
    const content = event.message.content.map((part) => {
      if (part.type === "text") return { ...part, text: masked.text(part.text) };
      if (part.type === "toolCall") {
        const args = rewriteStrings(part.arguments, masked.text);
        // Pi 在 argumentsError 中保留无法解析的原文；删掉原文但保留拒绝执行的语义。
        return part.argumentsError
          ? { ...part, arguments: args, argumentsError: "Invalid JSON arguments (raw input redacted)" }
          : { ...part, arguments: args };
      }
      return part;
    });
    if (!masked.changed && !content.some((part) => part.type === "toolCall" && part.argumentsError)) return;
    commit(masked.added, ctx, "助手消息");
    return { message: { ...event.message, content } };
  });

  pi.on("tool_call", (event) => {
    // Pi 深拷贝 arguments 后才校验，并把该副本作为 input 传入；必须就地更新 input。
    const input = event.input as Record<string, unknown>;
    for (const [name, value] of Object.entries(input)) input[name] = rewriteStrings(value, ob.unmask);
  });

  pi.on("tool_result", (event, ctx) => {
    if (!enabled) return;
    const masked = redact();
    const content = event.content.map((part) => part.type === "text" ? { ...part, text: masked.text(part.text) } : part);
    const structuredContent = rewriteStrings(event.structuredContent, masked.text);
    const details = rewriteStrings(event.details, masked.text);
    if (!masked.changed) return;
    commit(masked.added, ctx, "工具输出");
    return { content, structuredContent, details };
  });

  pi.on("before_agent_start", (event) => {
    const rule =
      "Text like {{PHONE_1}} or {{SK_2}} is a placeholder for a redacted sensitive value. Use placeholders verbatim in tool arguments; they are restored to the real values locally before execution. Never ask the user for the real value.";
    const guidelines = event.systemPromptOptions.promptGuidelines;
    if (guidelines && !guidelines.includes(rule)) guidelines.push(rule);
  });

  pi.registerCommand("obfuscate", {
    description: "敏感数据混淆：/obfuscate [on|off|list]",
    handler: async (args, ctx) => {
      const arg = args.trim();
      if (arg === "on" || arg === "off") {
        enabled = arg === "on";
        ctx.ui.notify(`敏感数据混淆已${enabled ? "开启" : "关闭（已有占位符仍会在工具调用时还原）"}`, "info");
        return;
      }
      if (arg === "list") {
        const lines = ob.entries().map(([ph]) => ph);
        ctx.ui.notify(lines.length ? lines.join("\n") : "暂无混淆记录", "info");
        return;
      }
      ctx.ui.notify(`混淆${enabled ? "开启" : "关闭"}，已记录 ${ob.entries().length} 项。用法：/obfuscate [on|off|list]`, "info");
    },
  });
}
