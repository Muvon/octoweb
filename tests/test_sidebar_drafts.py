"""Exercise the real sidebar DOM across workspace unmount and cold hydration."""
from sidebar_harness import check_sidebar


def test_sidebar_drafts():
    check_sidebar(r"""
    window.addEventListener('load', async () => { try {
      const input = document.getElementById('prompt-input'), text = '  keep\nthis  ';
      const check = (ok, why) => { if (!ok) throw Error(why); };
      function type(value) { input.value = value; input.dispatchEvent(new Event('input')); }
      function mount(sid, saved) {
        __addSession(sid, 'chat', 'octoweb', 'ready');
        __mountDraft(sid, structuredClone(saved));
        __switchSession(sid);
      }
      const empty = {text:'', images:[], docs:[]};
      mount(1, empty); type(text);
      const file = new File(['pixels'], 'a.png', {type:'image/png'});
      const paste = new Event('paste');
      Object.defineProperty(paste, 'clipboardData', {value:{items:[{type:file.type,getAsFile:()=>file}]}});
      input.dispatchEvent(paste);
      // Switch before the asynchronous file reader can finish.
      __removeSession(1,true); mount(2,empty); type('other chat');
      await new Promise(resolve => {
        const timer = setInterval(() => {
          if (ipcMessages.some(m => m.type==='acp_draft' && m.edit.part==='files')) {
            clearInterval(timer); resolve();
          }
        },10);
      });
      check(!document.querySelector('.img-thumb'), 'image leaked to other chat');
      __removeSession(2,true); mount(1,empty);
      const image = () => document.querySelector('.img-thumb img')?.getAttribute('src');
      check(input.value===text && image()==='data:image/png;base64,cGl4ZWxz','remount lost text or image');
      const writes = ipcMessages.filter(m=>m.type==='acp_draft' && m.session_id===1);
      const saved = {text:writes.find(m=>m.edit.part==='text').edit.value,...writes.find(m=>m.edit.part==='files').edit.value};
      check(!writes.filter(m=>m.edit.part==='text').some(m=>JSON.stringify(m).includes('cGl4ZWxz')), 'typing resent image data');
      __removeSession(1,false); mount(1,saved);
      check(input.value===text && image()==='data:image/png;base64,cGl4ZWxz', 'cold mount lost draft');
      __injectPrompt('independent action');
      check(input.value === text && image(), 'Ask AI consumed draft');
      check(!ipcMessages.find(m=>m.type==='acp_prompt').images.length,'Ask AI sent draft image');
      document.querySelector('.img-thumb .rm').click(); type('');
      check(writes.length && ipcMessages.some(m=>m.type==='acp_draft' && m.edit.part==='files' && !m.edit.value.images.length), 'removed image not saved');
      check(ipcMessages.some(m=>m.type==='acp_draft' && m.edit.part==='text' && m.edit.value===''),'removed text not saved');
      type('final');
      input.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter'}));
      check(!input.value && ipcMessages.some(m=>m.type==='acp_draft' && m.edit.part==='clear'), 'submitted draft resurrected');
      __removeSession(1,true); mount(2,empty);
      check(input.value==='other chat' && !image(),'other draft lost');
      document.body.textContent='PASS';
    } catch(e) { document.body.textContent = 'FAIL: '+e; } });
    """)


if __name__ == '__main__':
    test_sidebar_drafts()
