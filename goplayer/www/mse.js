// 双轨 MSE 引擎。
// 为什么不用 go2rtc 自带的 stream.html：它把音/视频混进一个 SourceBuffer，
// 而服务端 muxer 给两条轨各建独立时间轴（各自从 0 累计时长），轨间起点差
// （音频 MP2→AAC 转码延迟、IPTV 源本身的 PTS 偏移）会固化成固定音画错位，
// 混流后播放端也无法再单独纠正其中一条轨。
// 这里视频/音频各开一条 MSE 连接（消费同一个 ffmpeg 进程的不同轨），
// 音频等视频首个关键帧分片后再入轨、对齐起点，之后周期性把音频时钟钉在视频时钟上；
// 剩余恒定偏移用音画延迟量（ms）校正。
//
// seek 铁律：currentTime 只能落在已缓冲区间内，且绝不在可能有挂起 seek 时
// remove() 掉其目标数据——否则 Chrome 解码管线会卡死在 HAVE_METADATA。

const VIDEO_OFFER = ['avc1.640033', 'avc1.64002A', 'avc1.640029']
  .filter(c => MediaSource.isTypeSupported(`video/mp4; codecs="${c}"`)).join(',');
const AUDIO_OFFER = 'mp4a.40.2';

function openTrack(el, wsURL, offer, gated, onFail) {
  const t = { el, offer, gated, queue: [], init: false, media: false, dead: false };
  t.ms = new MediaSource();
  t.url = URL.createObjectURL(t.ms);
  el.src = t.url;
  t.ms.addEventListener('sourceopen', () => {
    t.ws = new WebSocket(wsURL);
    t.ws.binaryType = 'arraybuffer';
    t.ws.onopen = () => t.ws.send(JSON.stringify({ type: 'mse', value: offer }));
    t.ws.onmessage = ev => {
      if (typeof ev.data === 'string') {
        const msg = JSON.parse(ev.data);
        if (msg.type === 'mse') {
          t.sb = t.ms.addSourceBuffer(msg.value);
          t.sb.mode = 'segments';
          t.sb.addEventListener('updateend', () => { pump(t); trim(t); });
        } else if (msg.type === 'error') {
          t.dead = true;          // 致命错误，避免随后的 onclose 再触发重连
          onFail(msg.value);
        }
      } else if (!t.init) {
        t.init = true;            // 首条二进制是 init 段（moov）
        t.queue.push(ev.data); pump(t);
      } else if (!t.gated) {
        if (!t.media) { t.media = true; t.onFirstMedia && t.onFirstMedia(); }
        t.queue.push(ev.data); pump(t);
      }
      // gated 期间的音频分片直接丢弃，入轨内容与视频起点对齐
    };
    t.ws.onclose = () => { if (!t.dead) { t.dead = true; onFail(); } };
    t.ws.onerror = () => {};
  }, { once: true });
  return t;
}

function pump(t) {
  if (t.dead || !t.sb || t.sb.updating || !t.queue.length) return;
  try { t.sb.appendBuffer(t.queue.shift()); } catch (e) { /* sb 忙，下个 updateend 重试 */ }
}

// 只裁掉既在播放头之前、又在 5 秒窗之外的旧数据
function trim(t) {
  const sb = t.sb, b = sb && sb.buffered;
  if (!b || !b.length || sb.updating) return;
  const end = b.end(b.length - 1), start = end - 5, start0 = b.start(0);
  if (start > start0 && t.el.currentTime > start + 0.1) sb.remove(start0, start);
}

function seekIn(t, pos) {
  const b = t.sb && t.sb.buffered;
  if (!b || !b.length) return false;
  // 目标（含 0.15s 余量）必须整段落进已缓冲区间，否则宁可不 seek
  const lo = b.start(0) + 0.05, hi = b.end(b.length - 1) - 0.15;
  if (pos < lo || pos > hi) return false;
  if (!t.el.seeking && Math.abs(t.el.currentTime - pos) < 0.05) return true;
  t.el.currentTime = pos;
  return true;
}

function playMedia(el) {
  el.play().catch(() => { if (!el.muted) { el.muted = true; el.play().catch(() => {}); } });
}

function closeTrack(t) {
  t.dead = true;
  t.ws && t.ws.close();
  t.el.removeAttribute('src');
  t.el.load();
  URL.revokeObjectURL(t.url);
}

// h: { delay, onLive, onDown(可重连的断流), onError(致命错误) }
function startAV(api, src, video, audio, h) {
  // api 为空 = 与页面同源（https 页面自动用 wss）
  const base = (api ? api.replace('http', 'ws')
    : (location.protocol === 'https:' ? 'wss://' : 'ws://') + location.host)
    + '/api/ws?src=' + encodeURIComponent(src);
  let delay = h.delay || 0, autoDelay = 0, measured = false, closed = false, vJumped = false;

  // 视频轨的错误才是致命的；音频轨出错（如频道无音轨）只当无声播放
  const v = openTrack(video, base, VIDEO_OFFER, false,
    msg => msg ? h.onError && h.onError(msg) : !closed && h.onDown && h.onDown());
  const a = openTrack(audio, base, AUDIO_OFFER, true, () => {});

  // 视频首分片 = 服务端等到了关键帧，此刻放开音频闸门，两轨起点对齐
  v.onFirstMedia = () => {
    clearTimeout(watchdog);
    a.gated = false;
    h.onLive && h.onLive();
  };
  const watchdog = setTimeout(() => { if (!v.media && !closed) h.onDown && h.onDown(); }, 20000);

  // 视频追直播沿：攒够半秒缓冲后跳到沿上；之后只在落后于裁剪边缘时跳（仍需落点在缓冲内）
  v.sbHook = setInterval(() => {
    const b = v.sb && v.sb.buffered;
    if (!b || !b.length) return;
    const end = b.end(b.length - 1);
    if (!vJumped) {
      if (end - b.start(0) > 0.5 && seekIn(v, end - 0.3)) {
        vJumped = true;
        playMedia(video);
      }
    } else if (video.currentTime < b.start(0)) {
      seekIn(v, end - 0.3);
    }
  }, 250);

  // 音频时钟钉在视频时钟上；delay>0 表示声音延后。
  // autoDelay：音轨缓冲尾恒落后视频尾的量 = ffmpeg 音频转码管线的固定延迟，
  // 开播后自测一次自动补掉，观众不按键也基本同步；[ ] 调的是人工余量 delay
  const tick = setInterval(() => {
    const vb = v.sb && v.sb.buffered, ab = a.sb && a.sb.buffered;
    if (!vJumped || !ab || !ab.length) return;
    if (vb && vb.length && vb.end(vb.length - 1) > 1.5 && ab.end(ab.length - 1) > 1.5) {
      // Δ 随管线预热会缓慢变化，用 EMA 持续跟踪而不是只测一次
      // 允许负值：音频轨起点可能超前（关键帧等待期计入音频时间轴）也可能滞后（转码延迟）
      const gap = Math.min(Math.max((vb.end(vb.length - 1) - ab.end(ab.length - 1)) * 1000, -2000), 2000);
      if (!measured) { autoDelay = gap; measured = true; }
      else autoDelay += (gap - autoDelay) * 0.1;
    }
    const hi = ab.end(ab.length - 1) - 0.2;
    const pos = Math.min(Math.max(video.currentTime - (autoDelay + delay) / 1000, ab.start(0) + 0.05), hi);
    if (Math.abs(audio.currentTime - pos) > 0.1) {
      if (seekIn(a, pos)) playMedia(audio);
    } else if (audio.paused) {
      playMedia(audio);   // 被自动播放策略拦住/中途被暂停时持续重试
    }
  }, 250);

  return {
    setDelay: ms => delay = ms,
    close() {
      closed = true;
      clearInterval(tick); clearInterval(v.sbHook); clearTimeout(watchdog);
      closeTrack(v); closeTrack(a);
    },
  };
}
