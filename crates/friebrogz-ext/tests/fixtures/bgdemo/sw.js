import { note } from './lib.js';

note('sw-start');

chrome.runtime.onInstalled.addListener((details) => note('onInstalled:' + details.reason));
chrome.runtime.onStartup.addListener(() => note('onStartup'));

chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  note('message:' + msg.type + ':' + (msg.n ?? ''));
  if (msg.type === 'ping') {
    // Answered later: the channel stays open because the listener returns true.
    setTimeout(() => sendResponse({ pong: msg.n, tab: sender.tab && sender.tab.id, frame: sender.frameId, url: sender.url }), 300);
    return true;
  }
  if (msg.type === 'tabs-send') {
    chrome.tabs
      .sendMessage(sender.tab.id, { type: 'from-bg', n: msg.n })
      .then((reply) => note('tabs.sendMessage-reply:' + JSON.stringify(reply)))
      .catch((e) => note('tabs.sendMessage-error:' + e.message));
    sendResponse({ started: true });
    return false;
  }
  if (msg.type === 'alarm') {
    chrome.alarms.create('demo', { delayInMinutes: 0.05 });
    sendResponse({ created: true });
    return false;
  }
  if (msg.type === 'promise') {
    return Promise.resolve({ viaPromise: msg.n });
  }
  if (msg.type === 'popup') {
    sendResponse({ fromBackground: 'hello popup' });
    return false;
  }
  return false;
});

chrome.runtime.onConnect.addListener((port) => {
  note('onConnect:' + port.name);
  port.onMessage.addListener((m) => {
    note('port-message:' + JSON.stringify(m));
    port.postMessage({ echo: m });
  });
  port.onDisconnect.addListener(() => note('port-disconnect:' + port.name));
  // The other direction: the background speaks first as well.
  port.postMessage({ hello: 'from background' });
});

chrome.alarms.onAlarm.addListener((alarm) => note('alarm:' + alarm.name));
