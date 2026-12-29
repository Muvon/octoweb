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


def test_waiting_cards():
    check_sidebar("""
        (async () => {
          const assert = (ok, msg) => { if (!ok) throw Error(msg); };
          const tick = () => new Promise(done => setTimeout(done, 160));
          const $ = sel => document.querySelector(sel);
          const label = {id:'label', component:'Text', text:'Go'};
          const button = (id, action) => ({id, component:'Button', child:'label', action});
          const go = {event:{name:'go'}};
          const link = {functionCall:{'@call':'openUrl', args:{url:'https://example.com'}}};
          const surface = (id, components, dataModel = {}) => ({version:'1.0', createSurface:{surfaceId:id, components, dataModel}});
          const card = (id, action = go) => surface(id, [
            {id:'root', component:'Column', children:['ask', 'note', 'send']},
            {id:'ask', component:'Text', text:'Question ' + id},
            {id:'note', component:'TextField', label:'Note', value:{'@path':'/note'}},
            button('send', action), label]);
          const update = (id, components) => ({version:'1.0', updateComponents:{surfaceId:id, components}});
          const data = id => ({version:'1.0', updateDataModel:{surfaceId:id, path:'/x', value:1}});
          const body = (message, more) => ({status:'pending', await_events:[], messages:[message], ...more});
          const waits = {await_events:['go'], holds_turn:true};
          const draw = (sid, file, message, more) => window.__a2uiUpdate(sid, file, body(message, more), true, 0);
          const tray = $('#waiting'), input = $('#prompt-input');
          const inTray = text => !tray.hidden && $('#waiting-card').textContent.includes(text);
          const inChat = text => Array.from(document.querySelectorAll('#messages .msg.ui')).find(c => c.textContent.includes(text));
          const pointers = () => Array.from(document.querySelectorAll('#messages .ask-pointer'), p => p.textContent);
          const sent = type => ipcMessages.filter(m => m.type === type);
          const type = async text => {
            input.focus();
            input.value = text;
            input.dispatchEvent(new Event('input'));
            input.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter', bubbles:true, cancelable:true}));
            await tick();
          };

          // Only a card with a question leaves the chat.
          window.__addSession(1, 'one', 'octoweb', 'ready');
          window.__switchSession(1);
          draw(1, 'info', surface('info', [{id:'root', component:'Text', text:'Just info'}]));
          draw(1, 'link', card('link', link));
          assert(tray.hidden && inChat('Just info') && inChat('Question link'), 'a card that asks nothing was pinned');
          draw(1, 'a', card('a'));
          assert(inTray('Question a') && !inChat('Question a'), 'question not above the message box');
          assert(pointers().join() === 'Waiting for your answer: Question a', 'wrong line in the chat: ' + pointers());
          assert(tray.getBoundingClientRect().height <= innerHeight * 0.4 + 1, 'pinned card too tall');
          window.__appendChunk(1, 'later text');

          // The newest is in front, unless a field of another one is in use.
          draw(1, 'b', card('b'));
          assert(inTray('Question b') && $('#waiting-count').textContent === '1 of 2', 'newest card not in front');
          const field = $('#waiting-card input');
          field.focus();
          field.value = 'half';
          field.dispatchEvent(new Event('input', {bubbles:true}));
          draw(1, 'c', card('c'));
          assert(inTray('Question b') && document.activeElement === field, 'a new card replaced the one in use');
          assert($('#waiting-count').textContent === '2 of 3', 'wrong count');
          $('#waiting-next').click();
          assert(inTray('Question a'), 'next did not step');
          $('#waiting-prev').click();
          assert(inTray('Question b') && $('#waiting-card input').value === 'half', 'half-filled field lost');
          document.querySelectorAll('.ask-pointer')[0].click();
          assert(inTray('Question a'), 'the line in the chat did not bring its card back');

          // Skipping: the card goes back to its place, locked, and the next one shows.
          ipcMessages.length = 0;
          $('#waiting-skip').click();
          assert(sent('a2ui_skip').length === 1 && sent('a2ui_skip')[0].file_id === 'a' && sent('a2ui_skip')[0].sid === 1, 'skip not sent');
          const a = inChat('Question a');
          assert(a && a.textContent.includes('You skipped this.') && a.querySelector('[data-answers]').disabled, 'skipped card not closed');
          assert(a.compareDocumentPosition(inLater()) & Node.DOCUMENT_POSITION_FOLLOWING, 'skipped card lost its place');
          function inLater() { return Array.from(document.querySelectorAll('#messages .msg.agent')).find(m => m.textContent.includes('later text')); }
          assert(!tray.hidden && $('#waiting-count').textContent.endsWith('of 2'), 'remaining cards not shown');
          window.__a2uiUpdate(1, 'a', {...body(card('a')), status:'skipped'}, true, 0); // Rust's echo
          assert(!inChat('Question a').classList.contains('resolved'), 'skipped card shows as processing');
          draw(1, 'a2', data('a'));
          assert(inChat('Question a'), 'a data update reopened a skipped card');
          draw(1, 'a3', update('a', [{id:'ask', component:'Text', text:'Question a again'}]), waits);
          assert(inTray('Question a again') && pointers().length === 3, 'a new question on a skipped card not shown');
          while (!tray.hidden) $('#waiting-skip').click();
          assert(!pointers().length && document.activeElement === input, 'focus not back in the message box');

          // A click answers; what the user filled in stays, and the outcome is shown in the chat.
          window.__setThinking(1, true, 0);
          draw(1, 'd', card('d'), waits);
          $('#waiting-card input').value = 'kept';
          $('#waiting-card input').dispatchEvent(new Event('input', {bubbles:true}));
          $('#waiting-card .a2ui-btn').click();
          window.__a2uiUpdate(1, 'd', {...body(card('d'), waits), status:'resolved'}, true, 0);
          assert(tray.hidden && inChat('Question d').querySelector('input').value === 'kept', 'answered card lost its content');
          window.__setThinking(1, false);
          assert(inChat('Question d').querySelector('[data-answers]').disabled, 'answered card can be answered again');
          await tick();

          // Typed words answer the card the turn is blocked on, and nothing else.
          window.__setThinking(1, true, 0);
          draw(1, 'e', card('e'), {await_events:['go'], holds_turn:false});
          ipcMessages.length = 0;
          await type('for later');
          assert(!sent('a2ui_reply').length && $('#queue-list').textContent.includes('for later'), 'card of another agent took the words');
          draw(1, 'f', card('f'), waits);
          await type('/help');
          assert(!sent('a2ui_reply').length && $('#queue-list').textContent.includes('/help'), 'slash command taken as an answer');
          input.focus();
          input.value = 'make it shorter';
          input.dispatchEvent(new Event('input'));
          input.dispatchEvent(new KeyboardEvent('keydown', {key:'Enter', ctrlKey:true, bubbles:true, cancelable:true}));
          await tick();
          assert(!sent('acp_cancel').length, 'the turn was stopped right after its answer');
          const reply = sent('a2ui_reply');
          assert(reply.length === 1 && reply[0].file_id === 'f' && reply[0].text === 'make it shorter', 'typed answer not sent');
          assert(!sent('acp_prompt').length && input.value === '', 'typed answer also sent as a prompt');
          assert(inChat('Question f') && inTray('Question e'), 'typed answer did not close its card');

          // Another chat has cards of its own; one drawn behind it waits there.
          window.__addSession(2, 'two', 'octoweb', 'ready');
          window.__switchSession(2);
          assert(tray.hidden, 'card shown in the wrong chat');
          draw(1, 'g', card('g'));
          assert(tray.hidden, 'card of a chat behind shown');
          window.__switchSession(1);
          assert(inTray('Question g'), 'chat did not open on its new card');
          window.__removeSession(1);
          assert(tray.hidden, 'card outlived its chat');

          // A popup in a pinned card covers the panel; the answer in it closes both.
          window.__switchSession(2);
          draw(2, 'p', surface('p', [
            {id:'root', component:'Modal', trigger:'open', content:'send'}, button('open', go),
            {...button('send', go), child:'inner'}, label, {id:'inner', component:'Text', text:'Send it'}]));
          assert(!tray.hidden, 'question in a popup not pinned');
          $('#waiting-card .a2ui-btn').click();
          const at = document.elementFromPoint(innerWidth / 2, 5);
          assert(at && at.closest('.a2ui-modal-overlay'), 'popup does not cover the panel');
          draw(2, 'q', card('q'));
          assert($('#waiting-card .a2ui-modal-overlay'), 'a new card replaced an open popup');
          ipcMessages.length = 0;
          $('#waiting-card .a2ui-modal-panel [data-answers]').click();
          assert(sent('a2ui_resolve').length === 1 && !$('.a2ui-modal-overlay') && inTray('Question q'), 'answer in a popup');

          // Restored: what waits is pinned however old, what was closed stays closed.
          const restored = {
            5: body(card('old')), 6: body(card('gone')), 7: body({version:'1.0', deleteSurface:{surfaceId:'gone'}}),
            90: {...body(card('done')), status:'resolved'}, 91: body(data('done')),
            92: {...body(card('passed')), status:'skipped'},
          };
          window.__addSession(3, 'three', 'octoweb', 'ready');
          window.__switchSession(3);
          window.__replayMessages(3, Array.from({length:100}, (_, i) => restored[i]
            ? {role:'ui', text:'r' + i, ts:i + 1, a2ui:restored[i]} : {role:'agent', text:'message ' + i, ts:i + 1}));
          assert(inTray('Question old') && pointers().length === 1, 'wrong cards after a restart: ' + pointers());
          assert(inChat('Question done').querySelector('[data-answers]').disabled
            && inChat('Question passed').textContent.includes('You skipped this.'), 'closed cards reopened');
          window.__a2uiUpdate(3, 'r5', {id:'r5', status:'pending', await_events:['go'], holds_turn:true}, true, 0);
          await type('typed after a restart');
          assert(sent('a2ui_reply').some(m => m.file_id === 'r5'), 'card marked live again does not take a typed answer');
          assert(!window.sidebarError, window.sidebarError);
        })().then(() => document.body.textContent = 'PASS',
                  e => document.body.textContent = 'FAIL: ' + (window.sidebarError || e.message));
        """)


if __name__ == "__main__":
    test_a2ui_click()
    test_a2ui_update_is_shown()
    test_waiting_cards()
