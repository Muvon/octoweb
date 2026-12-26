"""Run with python3 tests/test_a2ui_click.py (CHROME may name a Chromium binary)."""
from sidebar_harness import check_sidebar


def test_a2ui_click():
    check_sidebar("""
        (async () => {
          const assert = (ok, msg) => { if (!ok) throw Error(msg); };
          const tick = () => new Promise(done => setTimeout(done, 160));
          for (const sid of [1, 2, 3]) {
            const queued = sid === 2, external = sid === 3, file = 'call-' + sid;
            window.__addSession(sid, 'chat', 'octoweb', 'ready');
            window.__switchSession(sid);
            if (!external) window.__setThinking(sid, true, 0); // Injected, not a user prompt
            const payload = {status: 'pending', await_events: ['approve'], messages: [
              {version:'1.0', createSurface:{surfaceId:'form'}},
              {version:'1.0', updateComponents:{surfaceId:'form', components:[
                {id:'root', component:'Button', child:'label', action:{event:{name:'approve'}}},
                {id:'label', component:'Text', text:'Approve'}]}}]};
            window.__a2uiUpdate(sid, file, payload, true);
            ipcMessages.length = 0;
            if (queued) window.__injectPrompt('next');
            const button = () => document.querySelector('.msg.ui .a2ui-btn');
            button().click();
            const answers = () => ipcMessages.filter(m => m.type === 'a2ui_resolve');
            const prompts = () => ipcMessages.filter(m => m.type === 'acp_prompt');
            assert(answers().length === 1 && answers()[0].file_id === file &&
              answers()[0].action.name === 'approve', 'first click did not answer the waiting call');
            window.__a2uiUpdate(sid, file, {...payload, status:'resolved'}, true);
            window['ack' + sid](); // successful return to render_ui, not a turn boundary
            await tick();
            if (!external) {
              assert(prompts().length === 0, 'queue ran before the answer turn finished');
              assert(button().closest('.msg').classList.contains('resolved'), 'form unlocked before turn end');
              button().click();
              assert(answers().length === 1, 'second click submitted a duplicate answer');
              window.__setThinking(sid, false); // BackgroundDone
              await tick();
            }
            assert(!button().closest('.msg').classList.contains('resolved'), 'form stayed locked');
            assert(prompts().length === Number(queued) && (!queued || prompts()[0].text === 'next'),
              'queued prompt not delivered exactly once after turn end');
          }
        })().then(() => document.body.textContent = 'PASS',
                  e => document.body.textContent = 'FAIL: ' + (window.sidebarError || e.message));
        """)


def test_a2ui_update_is_shown():
    check_sidebar("""
        (async () => {
          const assert = (ok, msg) => { if (!ok) throw Error(msg); };
          const tick = () => new Promise(done => setTimeout(done, 400));
          const host = document.getElementById('messages');
          host.style.scrollBehavior = 'auto'; // the headless page runs no smooth scrolling
          const cards = () => Array.from(document.querySelectorAll('.msg.ui'));
          const text = id => ({version:'1.0', updateComponents:{surfaceId:id.split(' ')[0], components:[
            {id:'root', component:'Text', text:id}]}});
          const create = id => ({version:'1.0', createSurface:{surfaceId:id}});
          const drop = id => ({version:'1.0', deleteSurface:{surfaceId:id}});
          const envelope = (...messages) => ({status:'pending', await_events:[], messages});
          const DAY = 86400000, start = Date.now() - 200 * DAY;
          const history = (count, surfaces) => Array.from({length:count}, (_, i) => surfaces[i]
            ? {role:'ui', text:'old-' + i, ts:start + i * DAY, a2ui:surfaces[i]}
            : {role:'agent', text:'message ' + i, ts:start + i * DAY});
          const scrollUp = () => {
            host.dispatchEvent(new Event('wheel'));
            host.scrollTop = 300;
            host.dispatchEvent(new Event('scroll')); // not sent by the headless page
          };
          const inView = card => {
            const c = card.getBoundingClientRect(), h = host.getBoundingClientRect();
            return c.bottom <= h.bottom + 1 && c.bottom > h.top;
          };

          // History: a card sits at its newest update, however far back that is.
          window.__addSession(1, 'one', 'octoweb', 'ready');
          window.__switchSession(1);
          window.__replayMessages(1, history(100, {
            5: envelope(create('a'), text('a first')), 8: envelope(text('a second')), 40: envelope(text('a third')),
            10: envelope(create('gone'), text('gone')), 90: envelope(drop('gone')),
            95: envelope(create('b'), text('b first')), 99: envelope(text('b second')),
          }));
          await tick();
          assert(cards().length === 1 && cards()[0].textContent.includes('b second'), 'newest record not shown');
          assert(cards()[0].dataset.logIndex === '99', 'card not at the last record');
          while (document.querySelector('.msg-more')) document.querySelector('.msg-more').click();
          assert(cards().length === 2, 'wrong cards in history: ' + cards().map(c => c.textContent));
          assert(cards()[0].textContent.includes('a third'), 'history shows an outdated card');
          assert(cards()[0].dataset.logIndex === '40', 'card not at its latest update');

          // Live: an update reaches a reader who scrolled up.
          await tick();
          scrollUp();
          await tick();
          assert(!inView(cards()[1]), 'reader did not scroll up');
          window.__a2uiUpdate(1, 'live-1', envelope(text('a live')), true, 0);
          await tick();
          let last = cards()[cards().length - 1];
          assert(last.textContent.includes('a live') && inView(last), 'updated card not brought into view');

          // A new card taller than the panel is followed to its end.
          const lines = Array.from({length:80}, (_, i) => 'l' + i);
          window.__a2uiUpdate(1, 'live-2', envelope({version:'1.0', createSurface:{surfaceId:'tall', components:[
            {id:'root', component:'Column', children:lines},
            ...lines.map(id => ({id, component:'Text', text:id}))]}}), true, 0);
          await tick();
          assert(inView(cards()[cards().length - 1]), 'tall new card left below the fold');

          // Closing a card, or marking a call answered, does not pull the reader down.
          scrollUp();
          await tick();
          const reading = host.scrollTop;
          window.__a2uiUpdate(1, 'live-1', {...envelope(text('a live')), status:'resolved'}, true, 0);
          window.__a2uiUpdate(1, 'live-3', envelope(drop('tall')), true, 0);
          await tick();
          assert(Math.abs(host.scrollTop - reading) < 2, 'reader moved without an update to see');

          // Another chat in front: the updated one opens on its card.
          window.__addSession(2, 'two', 'octoweb', 'ready');
          window.__switchSession(2);
          window.__a2uiUpdate(1, 'live-4', envelope(text('b live')), true, 0);
          assert(document.querySelectorAll('.msg.ui').length === 0, 'card drawn in the wrong chat');
          window.__switchSession(1);
          await tick();
          last = cards()[cards().length - 1];
          assert(last.textContent.includes('b live') && inView(last), 'chat did not open on the updated card');

          // An answer to an earlier call keeps what later calls put on the card.
          window.__a2uiUpdate(1, 'ask', {...envelope(text('b question')), await_events:['ok']}, true, 0);
          window.__a2uiUpdate(1, 'live-5', envelope(text('b newer')), true, 0);
          window.__a2uiUpdate(1, 'ask', {...envelope(text('b question')), await_events:['ok'], status:'resolved'}, true, 0);
          assert(cards().some(c => c.textContent.includes('b newer')), 'answer rolled the card back');
          window.__a2uiUpdate(1, 'live-6', envelope(drop('b')), true, 0);
          window.__a2uiUpdate(1, 'live-5', {...envelope(text('b newer')), status:'resolved'}, true, 0);
          assert(!cards().some(c => c.textContent.includes('b ')), 'closed card came back');
        })().then(() => document.body.textContent = 'PASS',
                  e => document.body.textContent = 'FAIL: ' + (window.sidebarError || e.message));
        """)


if __name__ == "__main__":
    test_a2ui_click()
    test_a2ui_update_is_shown()
