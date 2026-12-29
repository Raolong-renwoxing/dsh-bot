use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardState, IsWindowEnabled, SetKeyboardState,
};

fn pump_until(panel: &mut Panel, done: impl Fn(&Panel) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while !done(panel) {
        assert!(Instant::now() < deadline, "{}", text(panel.status));
        let mut msg = MSG::default();
        if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
            assert!(panel.dispatch(&msg));
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn hidden_dialog_opens_and_rejects_empty_drafts() {
    let mut panel = Panel::create(0).unwrap();
    assert_eq!(unsafe { IsWindowVisible(panel.window) }, 0);
    assert_eq!(text(panel.window), "ChaoBot 快捷输入");
    assert_eq!(text(panel.send), "发送(&S)");
    set_text(panel.draft, "  ");
    unsafe { SendMessageW(panel.send, BM_CLICK, 0, 0) };
    pump_until(&mut panel, |p| text(p.status).contains("请先输入"));
    assert_eq!(text(panel.draft), "  ");
}

#[test]
fn utf16_selection_replaces_a_surrogate_pair_and_ctrl_a_selects_all() {
    let mut panel = Panel::create(0).unwrap();
    set_text(panel.draft, "甲🚀乙\r\n下一行");
    unsafe {
        SendMessageW(panel.draft, EM_SETSEL, 1, 3);
        SendMessageW(panel.draft, WM_CHAR, '中' as usize, 1);
        assert_eq!(text(panel.draft), "甲中乙\r\n下一行");
        let mut saved = [0u8; 256];
        assert_ne!(GetKeyboardState(saved.as_mut_ptr()), 0);
        let mut ctrl = saved;
        ctrl[VK_CONTROL as usize] = 0x80;
        assert_ne!(SetKeyboardState(ctrl.as_ptr()), 0);
        panel.dispatch(&MSG {
            hwnd: panel.draft,
            message: WM_KEYDOWN,
            wParam: b'A' as usize,
            ..Default::default()
        });
        assert_ne!(SetKeyboardState(saved.as_ptr()), 0);
        SendMessageW(panel.draft, WM_CHAR, '替' as usize, 1);
        assert_eq!(text(panel.draft), "替");
    }
}

const DRAFT_TEXT: &str = "明天的安排 🥔\r\n再看一眼 \"diff\"";

fn read_request(listener: &TcpListener) -> TcpStream {
    let (stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut input = BufReader::new(stream);
    let mut first = String::new();
    input.read_line(&mut first).unwrap();
    assert_eq!(first, "POST /api/sessions/chaobot/messages HTTP/1.1\r\n");
    let mut size = None;
    for line in (&mut input).lines() {
        let line = line.unwrap().to_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("content-length:") {
            size = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; size.unwrap()];
    input.read_exact(&mut body).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"content": DRAFT_TEXT})
    );
    input.into_inner()
}

fn reply(stream: &mut TcpStream, body: &str) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

#[test]
fn click_waits_for_acceptance_and_retains_rejected_draft() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut panel = Panel::create(listener.local_addr().unwrap().port()).unwrap();
    let (release, wait) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut stream = read_request(&listener);
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        reply(&mut stream, r#"{"ok":false,"message":"会话忙"}"#);
        reply(&mut read_request(&listener), r#"{"ok":true}"#);
        listener
    });

    set_text(panel.draft, DRAFT_TEXT);
    unsafe { SendMessageW(panel.send, BM_CLICK, 0, 0) };
    pump_until(&mut panel, |p| unsafe { IsWindowEnabled(p.send) == 0 });
    assert_eq!(text(panel.draft), DRAFT_TEXT);
    unsafe { PostMessageW(panel.window, SUBMIT, 0, 0) };
    release.send(()).unwrap();
    pump_until(&mut panel, |p| text(p.status) == "会话忙");
    assert_eq!(text(panel.draft), DRAFT_TEXT);
    assert_ne!(unsafe { IsWindowEnabled(panel.send) }, 0);
    unsafe { SendMessageW(panel.send, BM_CLICK, 0, 0) };
    pump_until(&mut panel, |p| text(p.status).contains("已接收"));
    assert!(text(panel.draft).is_empty());
    let listener = server.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn ctrl_enter_sends_one_draft_and_preserves_it_on_disconnect() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut panel = Panel::create(listener.local_addr().unwrap().port()).unwrap();
    let server = thread::spawn(move || {
        drop(read_request(&listener));
        listener
    });
    set_text(panel.draft, DRAFT_TEXT);
    let enter = MSG {
        hwnd: panel.draft,
        message: WM_KEYDOWN,
        wParam: VK_RETURN as usize,
        ..Default::default()
    };
    unsafe {
        let mut saved = [0u8; 256];
        assert_ne!(GetKeyboardState(saved.as_mut_ptr()), 0);
        let mut ctrl = saved;
        ctrl[VK_CONTROL as usize] = 0x80;
        assert_ne!(SetKeyboardState(ctrl.as_ptr()), 0);
        panel.dispatch(&enter);
        assert_ne!(SetKeyboardState(saved.as_ptr()), 0);
    }
    pump_until(&mut panel, |p| text(p.status).contains("核对"));
    assert_eq!(text(panel.draft), DRAFT_TEXT);
    assert_ne!(unsafe { IsWindowEnabled(panel.send) }, 0);
    let listener = server.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn never_follows_redirects_or_confirms_malformed_receipts() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let target = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let redirect = target.local_addr().unwrap();
    let server = thread::spawn(move || {
        write!(read_request(&listener), "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{redirect}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        reply(&mut read_request(&listener), r#"{"ok":"true"}"#);
        reply(&mut read_request(&listener), r#"{"ok":true}"#);
    });
    assert!(delivery::submit(port, "chaobot", DRAFT_TEXT).is_err());
    target.set_nonblocking(true).unwrap();
    assert_eq!(
        target.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(delivery::submit(port, "chaobot", DRAFT_TEXT).is_err());
    assert!(delivery::submit(port, "chaobot", DRAFT_TEXT).is_ok());
    server.join().unwrap();
}
