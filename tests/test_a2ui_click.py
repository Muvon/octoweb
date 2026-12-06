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


if __name__ == "__main__":
    test_a2ui_click()
