// Imported by the service worker as an ES module (checks that module imports work).
let queue = Promise.resolve();

// Appends to storage.local.log (in order) and prints a line the test harness greps for.
export function note(message) {
  console.log('FZ-NOTE ' + message);
  queue = queue.then(async () => {
    const { log = [] } = await chrome.storage.local.get('log');
    log.push(message);
    await chrome.storage.local.set({ log });
  });
  return queue;
}
