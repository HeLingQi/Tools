const $ = id => document.getElementById(id);
// 频道 = 服务端 go2rtc.yaml 里 streams 定义的流名，页面上不做增删
let channels = [];
let cur = -1, osdTimer, numBuf = '', numTimer, engine = null, retryTID = 0;
let avDelay = +localStorage.avDelay || 0;

function setState(text, cls) { $('state').textContent = text; $('state').className = cls; }

async function play(i) {
  if (!channels.length) return;
  clearTimeout(retryTID);
  cur = i = (i + channels.length) % channels.length;
  $('msg').textContent = '';
  setState('连接中', '');
  localStorage.ch = channels[i];
  $('num').textContent = $('osdNum').textContent = i + 1;
  $('name').textContent = $('osdName').textContent = document.title = channels[i];
  $('osd').classList.add('show');
  clearTimeout(osdTimer);
  osdTimer = setTimeout(() => $('osd').classList.remove('show'), 3000);
  document.querySelectorAll('li').forEach((li, j) => {
    if (li.classList.toggle('on', i === j)) li.scrollIntoView({ block: 'nearest' });
  });
  engine?.close();
  // src 直接用流名；MP2→AAC 转码模板写在服务端 yaml 里
  engine = startAV('', channels[i], $('v'), $('a'), {
    delay: avDelay,
    onLive: () => setState('直播', 'live'),
    onDown: () => { setState('重连中', ''); retryTID = setTimeout(() => play(cur), 2000); },
    onError: m => { setState('出错', 'err'); $('msg').textContent = m; },
  });
}

function render() {
  $('list').replaceChildren(...channels.map((c, i) => {
    const li = document.createElement('li');
    li.textContent = c;
    li.onclick = () => play(i);
    return li;
  }));
}

// 调音画同步：] 声音延后 50ms，[ 声音提前 50ms，记在本浏览器里
function shiftDelay(d) {
  avDelay += d;
  localStorage.avDelay = avDelay;
  engine?.setDelay(avDelay);
  clearTimeout(osdTimer);
  $('osdNum').textContent = '';
  $('osdName').textContent = avDelay ? `声音${avDelay > 0 ? '延后' : '提前'} ${Math.abs(avDelay)}ms` : '音画同步';
  $('osd').classList.add('show');
  osdTimer = setTimeout(() => $('osd').classList.remove('show'), 2000);
}

(async () => {
  try {
    // 优先读有序频道表（保留 txt 源文件原始顺序），无则回退 streams map
    let res = await fetch('api/playlist');
    if (res.ok) {
      channels = await res.json();
    } else {
      res = await fetch('api/streams');
      if (!res.ok) throw new Error('HTTP ' + res.status);
      channels = Object.keys(await res.json()).sort((a, b) => a.localeCompare(b, 'zh'));
    }
    render();
  } catch (e) {
    $('msg').textContent = '频道列表加载失败：' + e.message;
  }
  // 打开链接直接续播上次看的台
  const last = localStorage.ch;
  if (last && channels.includes(last)) play(channels.indexOf(last));
})();

// 自动播放被拦时音频会先静音，观众任意点击/按键后恢复出声
['pointerdown', 'keydown'].forEach(ev =>
  document.addEventListener(ev, () => { $('a').muted = false; }, { once: true, capture: true }));

// PWA：满足 Chrome 安装条件后显示站内提示，安装后以独立窗口启动
let installPrompt;
const installBar = $('installBar');
if ('serviceWorker' in navigator) {
  addEventListener('load', () => navigator.serviceWorker.register('/sw.js').catch(() => {}));
}
addEventListener('beforeinstallprompt', e => {
  e.preventDefault();
  installPrompt = e;
  if (!matchMedia('(display-mode: standalone)').matches) installBar.hidden = false;
});
$('install').onclick = async () => {
  if (!installPrompt) return;
  installPrompt.prompt();
  await installPrompt.userChoice;
  installPrompt = null;
  installBar.hidden = true;
};
$('installClose').onclick = () => { installBar.hidden = true; };
addEventListener('appinstalled', () => { installPrompt = null; installBar.hidden = true; });

const SMALL = matchMedia('(max-width: 700px), (orientation: landscape) and (max-height: 500px)');
// 小屏（手机）默认收起频道列表，画面干净；点 footer 按钮展开
if (SMALL.matches) { document.body.classList.add('nolist'); $('tog').classList.remove('on'); }

$('prev').onclick = () => play(cur - 1);
$('next').onclick = () => play(cur + 1);
$('tog').onclick = () => $('tog').classList.toggle('on', !document.body.classList.toggle('nolist'));
// 全屏只全视频区（不连 footer），并在手机上顺势锁定横屏；iOS 不支持 orientation.lock 会静默失败
$('fs').onclick = async () => {
  if (document.fullscreenElement) { document.exitFullscreen(); return; }
  await document.querySelector('main').requestFullscreen().catch(() => {});
  try { await screen.orientation.lock('landscape'); } catch {}
};
document.addEventListener('keydown', e => {
  if (e.target.tagName === 'INPUT') return;
  if (e.key === 'ArrowUp' || e.key === 'PageUp') { e.preventDefault(); play(cur - 1); }
  else if (e.key === 'ArrowDown' || e.key === 'PageDown') { e.preventDefault(); play(cur + 1); }
  else if (e.key === 'f' || e.key === 'F') $('fs').onclick();
  else if (e.key === 'l' || e.key === 'L') $('tog').onclick();
  else if (e.key === '[') shiftDelay(-50);
  else if (e.key === ']') shiftDelay(50);
  else if (/^[0-9]$/.test(e.key)) {
    clearTimeout(osdTimer);
    $('osdNum').textContent = numBuf += e.key;
    $('osdName').textContent = '';
    $('osd').classList.add('show');
    clearTimeout(numTimer);
    numTimer = setTimeout(() => {
      const n = +numBuf; numBuf = '';
      n >= 1 && n <= channels.length ? play(n - 1) : $('osd').classList.remove('show');
    }, 1000);
  }
});
