(async () => {
  const action = '__ACTION__', time = __TIME_MS__;
  // Weak references neither retain detached effects nor revive cancelled animations.
  const key = Symbol.for('octoweb.pausedAnimations');
  const owned = window[key] ??= new WeakSet();
  let affected = 0, skipped = 0;
  const ready = [];
  function visit(doc) {
    for (const a of doc.getAnimations()) {
      if (!(a.timeline instanceof doc.defaultView.DocumentTimeline)) { skipped++; continue; }
      if (action === 'resume') {
        if (!owned.delete(a)) continue;
        a.play();
      } else {
        if (a.playState === 'running') owned.add(a);
        a.pause();
        if (action === 'seek') a.currentTime = time;
      }
      affected++;
      ready.push(a.ready);
    }
    for (const frame of doc.querySelectorAll('iframe,frame')) {
      if (frame.contentDocument) visit(frame.contentDocument);
    }
  }
  visit(document);
  await Promise.all(ready);
  // Let WebKit paint the held state before a subsequent viewport capture.
  await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  return { affected, skipped };
})()
