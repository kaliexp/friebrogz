// Runs on the local test page. Reports through the document title and data attributes.
(function () {
  const out = {};
  function show() {
    document.title = 'FZ ' + JSON.stringify(out);
  }

  // Answers to tabs.sendMessage from the background.
  chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
    if (msg.type === 'from-bg') {
      out.fromBg = msg.n;
      document.body.setAttribute('data-fz-from-bg', String(msg.n));
      show();
      sendResponse({ ack: msg.n });
    }
  });

  async function ping(n) {
    const reply = await chrome.runtime.sendMessage({ type: 'ping', n });
    out['ping' + n] = reply;
    show();
  }

  ping(1);
  chrome.runtime.sendMessage({ type: 'tabs-send', n: 7 });
  chrome.runtime.sendMessage({ type: 'alarm' });
  chrome.runtime.sendMessage({ type: 'promise', n: 3 }).then((r) => {
    out.promise = r;
    show();
  });

  // A port, with traffic in both directions. It is closed once the echo arrived, so that the
  // background is free to stop when it idles.
  const port = chrome.runtime.connect({ name: 'demo-port' });
  port.onMessage.addListener((m) => {
    if (m.hello) {
      out.portHello = m.hello;
      port.postMessage({ from: 'content' });
    } else if (m.echo) {
      out.portEcho = m.echo;
      port.disconnect();
    }
    show();
  });

  // The page asks for another round trip later (to restart a stopped background).
  document.addEventListener('fz-again', () => ping(2));
})();
