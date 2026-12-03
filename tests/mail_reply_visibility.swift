// Run via cargo test hidden_mail_reply_is_visible_when_fitted -- --ignored
import AppKit
import WebKit

// Leave the view detached: fitting the refreshed reply must not need animation frames.
let app = NSApplication.shared
let config = WKWebViewConfiguration()
config.websiteDataStore = .nonPersistent()
let ipc = WKUserScript(source: "window.ipc = {postMessage() {}}",
                       injectionTime: .atDocumentStart, forMainFrameOnly: true)
config.userContentController.addUserScript(ipc)
let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 800, height: 600), configuration: config)

final class Check: NSObject, WKNavigationDelegate {
    func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
        view.evaluateJavaScript("""
            const mail = window.__mail;
            const msg = {id:1, date:1, subject:'Test', from:{addr:'a@example.test'},
                         cc:[], to:[], body_loaded:true, seen:true};
            mail.setup({ws:'w', accounts:[{key:'a'}], block_images:true});
            mail.open('a','t',false);
            mail.thread({account:'a', thread:'t', messages:[msg]});
            const reply = {...msg, id:2, html:'<p>Test reply</p>', text:'Test reply'};
            mail.thread({account:'a', thread:'t', messages:[msg,reply]});
            const frame = document.querySelector('iframe.mail');
            getComputedStyle(frame).opacity;
            """) { _, error in
            if let error = error { fatalError(error.localizedDescription) }
            self.checkReply(view)
        }
    }

    func checkReply(_ view: WKWebView) {
        view.evaluateJavaScript("""
            (() => {
                const doc = frame.contentDocument;
                if (doc?.URL !== 'about:srcdoc' || !frame.classList.contains('fitted')) return null;
                const style = getComputedStyle(frame);
                return [document.visibilityState, doc.body.innerText.trim(),
                        String(frame.offsetHeight >= doc.body.getBoundingClientRect().height
                               && doc.body.getBoundingClientRect().height > 0),
                        style.visibility, style.opacity];
            })()
            """) { result, error in
            if let error = error { fatalError(error.localizedDescription) }
            guard let state = result as? [String] else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { self.checkReply(view) }
                return
            }
            guard state == ["hidden", "Test reply", "true", "visible", "1"] else {
                fputs("Unexpected fitted reply: \(state)\n", stderr)
                exit(1)
            }
            exit(0)
        }
    }
}

let check = Check()
view.navigationDelegate = check
let html = String(decoding: FileHandle.standardInput.readDataToEndOfFile(), as: UTF8.self)
view.loadHTMLString(html, baseURL: nil)
RunLoop.main.run(until: Date(timeIntervalSinceNow: 15))
fatalError("Timed out waiting for fitted reply")
