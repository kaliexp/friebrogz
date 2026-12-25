chrome.runtime.sendMessage({ type: 'popup' }).then((reply) => {
  document.getElementById('out').textContent = 'background says: ' + reply.fromBackground;
  document.title = 'popup ok';
}, (e) => {
  document.getElementById('out').textContent = 'error: ' + e.message;
});
