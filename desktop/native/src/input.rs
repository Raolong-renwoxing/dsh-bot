use crate::{editor, feed::Event, view::Theme};
use async_channel::Sender;
use gpui::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::Cell, ptr::null_mut, rc::Rc};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::{EM_SETLIMITTEXT, EM_SETREADONLY, EM_SETSEL, EM_GETLINECOUNT, EM_SETPASSWORDCHAR},
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

pub struct Input {
    pub hwnd: HWND,
    font: Cell<HFONT>,
    last: Cell<[i32; 5]>,
    parent: HWND,
    state: Box<EditState>,
}

struct EditState {
    tx:Sender<Event>,
    hwnd:HWND,
    single:bool,
    ime:Cell<bool>,
    ime_end:Cell<Option<std::time::Instant>>,
    ink:Cell<u32>,
    hint_color:Cell<u32>,
    paper:Cell<u32>,
    hint:std::cell::RefCell<Vec<u16>>,
    brush:Cell<HBRUSH>,
    layout:Cell<(bool,i32)>,
}

fn color(c:u32)->u32{ c.swap_bytes()>>8 }

unsafe extern "system" fn parent_proc(hwnd:HWND,message:u32,w:WPARAM,l:LPARAM,id:usize,data:usize)->LRESULT {
    unsafe {
        let s=&*(data as *const EditState);
        if message==WM_NCDESTROY {RemoveWindowSubclass(hwnd,Some(parent_proc),id);}
        if l as HWND==s.hwnd {
            if matches!(message,WM_CTLCOLOREDIT|WM_CTLCOLORSTATIC) && !s.brush.get().is_null(){
                SetTextColor(w as HDC,color(s.ink.get()));
                SetBkColor(w as HDC,color(s.paper.get()));
                return s.brush.get() as _;
            }
            if message==WM_COMMAND && (w>>16)==EN_CHANGE as usize{
                let layout=(GetWindowTextLengthW(s.hwnd)>0,SendMessageW(s.hwnd,EM_GETLINECOUNT,0,0) as i32);
                if s.layout.replace(layout)!=layout || s.single {let _=s.tx.try_send(Event::Edited);}
            }
        }
        DefSubclassProc(hwnd,message,w,l)
    }
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    unsafe {
        if message == WM_NCDESTROY {
            RemoveWindowSubclass(hwnd, Some(edit_proc), id);
        }
        let s=&*(data as *const EditState);
        if message==WM_SETTEXT {
            let result=DefSubclassProc(hwnd,message,w,l);
            s.layout.set((GetWindowTextLengthW(hwnd)>0,SendMessageW(hwnd,EM_GETLINECOUNT,0,0) as i32));
            return result;
        }
        if message==WM_IME_STARTCOMPOSITION {s.ime.set(true);}
        if message==WM_IME_ENDCOMPOSITION {s.ime.set(false);s.ime_end.set(Some(std::time::Instant::now()));}
        if message==WM_KILLFOCUS {s.ime.set(false);}
        if message==WM_PAINT && GetWindowTextLengthW(hwnd)==0 && !s.ime.get(){
            let result=DefSubclassProc(hwnd,message,w,l);
            let hint=s.hint.borrow();
            if !hint.is_empty(){
                let dc=GetDC(hwnd);
                if !dc.is_null(){
                    let old=SelectObject(dc,SendMessageW(hwnd,WM_GETFONT,0,0) as _);
                    SetTextColor(dc, color(s.hint_color.get()));
                    SetBkMode(dc,TRANSPARENT as i32);
                    let mut area=RECT::default();GetClientRect(hwnd,&mut area);area.left+=2;
                    DrawTextW(dc,hint.as_ptr(),hint.len() as i32,&mut area,DT_SINGLELINE|DT_END_ELLIPSIS|DT_NOPREFIX);
                    SelectObject(dc,old); ReleaseDC(hwnd,dc);
                }
            }
            return result
        }
        let ctrl=GetKeyState(VK_CONTROL as i32)<0;
        let enter=GetKeyState(VK_SHIFT as i32)>=0||s.single;
        // Swallow the Enter that confirms an IME candidate: composing now,
        // or within 50ms after composition ended (mirrors the React client).
        let ime_blocked=s.ime.get() || editor::composing(hwnd)
            || s.ime_end.get().is_some_and(|at|at.elapsed()<std::time::Duration::from_millis(50));
        if message==WM_CHAR && (w==10 || w==11 || w==27 || (w==13 && enter)) && !ime_blocked{return 0;}
        if message == WM_KEYDOWN && !ime_blocked {
            let key=w as u32;
            if (key==13 && enter) || key==27 || (ctrl && key==75) || (s.single && matches!(key,38|40)){
                if l & (1 << 30)==0 || matches!(key,38|40){
                    let _=s.tx.try_send(if key==13 && !s.single {Event::Submit}else{Event::Key(key)});
                }
                return 0
            }
            if ctrl && w == b'A' as usize {
                SendMessageW(hwnd, EM_SETSEL, 0, -1);
                return 0;
            }
        }
        DefSubclassProc(hwnd, message, w, l)
    }
}

impl Input {
    pub fn new(window: &Window, tx: Sender<Event>,single:bool) -> Rc<Self> {
        let RawWindowHandle::Win32(parent) =
            HasWindowHandle::window_handle(window).unwrap().as_raw()
        else {
            unreachable!()
        };
        unsafe {
            let parent = parent.hwnd.get() as HWND;
            SetWindowLongPtrW(
                parent,
                GWL_STYLE,
                GetWindowLongPtrW(parent, GWL_STYLE) | WS_CLIPCHILDREN as isize,
            );
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED,
                w!("EDIT"),
                w!(""),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_TABSTOP
                    | (if single {ES_AUTOHSCROLL} else {ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL}) as u32,
                0,
                0,
                1,
                1,
                parent,
                null_mut(),
                null_mut(),
                null_mut(),
            );
            assert!(!hwnd.is_null(), "无法创建原生编辑框");
            assert_ne!(SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA), 0);
            // The boxed sender stays at the same address until the subclass is removed.
            let state=Box::new(EditState{hwnd,tx,single,ime:Cell::default(),ime_end:Cell::default(),ink:Cell::default(),hint_color:Cell::default(),paper:Cell::default(),brush:Cell::new(null_mut()),layout:Cell::new((false,1)),hint:Default::default()});
            let ptr=(&*state as *const EditState) as usize;
            assert_ne!(SetWindowSubclass(parent,Some(parent_proc),hwnd as usize,ptr),0);
            assert_ne!(
                SetWindowSubclass(
                    hwnd,
                    Some(edit_proc),
                    1,
                    ptr
                ),
                0
            );
            SendMessageW(hwnd, EM_SETLIMITTEXT, 1_048_576, 0);
            Rc::new(Self {
                hwnd,
                font: Cell::new(null_mut()),
                last: Cell::new([0; 5]),
                parent,state,
            })
        }
    }

    pub fn visible(&self,show:bool){
        unsafe { if (IsWindowVisible(self.hwnd)!=0)!=show {ShowWindow(self.hwnd, if show{SW_SHOWNOACTIVATE}else{SW_HIDE});} }
    }
    pub fn password(&self, secret: bool) {
        unsafe {
            SendMessageW(self.hwnd, EM_SETPASSWORDCHAR, if secret { 0x25cf } else { 0 }, 0);
            // A layered EDIT can retain its previous pixels until the next keystroke.
            InvalidateRect(self.hwnd, null_mut(), 1);
        }
    }
    pub fn layout(&self)->(bool,i32){self.state.layout.get()}
    pub fn place(&self, bounds: Bounds<Pixels>, scale: f32, theme:Theme,paper:u32,hint:&str) {
        let s=&self.state;
        let hint:Vec<_>=hint.encode_utf16().collect();
        unsafe{
            if s.paper.get()!=paper || s.ink.get()!=theme.ink || s.hint_color.get()!=theme.dim || *s.hint.borrow()!=hint {
                s.paper.set(paper);s.ink.set(theme.ink);s.hint_color.set(theme.dim);s.hint.replace(hint);
                let prev=s.brush.replace(CreateSolidBrush(color(paper)));
                if !prev.is_null(){DeleteObject(prev);}
                InvalidateRect(self.hwnd,null_mut(),1);
            }
        }
        self.visible(true);
        let device = |value: Pixels| (f32::from(value) * scale).round() as i32;
        let rect = [
            device(bounds.origin.x),
            device(bounds.origin.y),
            device(bounds.size.width),
            device(bounds.size.height),
            (14.5 * scale).round() as i32,
        ];
        let prev = self.last.replace(rect);
        if prev == rect {
            return;
        }
        unsafe {
            if prev[4] != rect[4] {
                let font = CreateFontW(
                    -rect[4],
                    0,
                    0,
                    0,
                    400,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET as u32,
                    0,
                    0,
                    CLEARTYPE_QUALITY as u32,
                    0,
                    w!("Microsoft YaHei UI"),
                );
                if !font.is_null() {
                    SendMessageW(self.hwnd, WM_SETFONT, font as usize, 1);
                    // Establish the CJK metrics before receiving the first character.
                    let dc = GetDC(self.hwnd);
                    if !dc.is_null() {
                        let prev = SelectObject(dc, font);
                        let mut extent = SIZE::default();
                        GetTextExtentPoint32W(dc, w!("输入消息"), 4, &mut extent);
                        let mem = CreateCompatibleDC(dc);
                        if !mem.is_null() {
                            let old = SelectObject(mem, font);
                            TextOutW(mem, 0, 0, w!("输入消息"), 4);
                            SelectObject(mem, old);
                            DeleteDC(mem);
                        }
                        SelectObject(dc, prev);
                        ReleaseDC(self.hwnd, dc);
                    }
                    let old = self.font.replace(font);
                    if !old.is_null() {
                        DeleteObject(old);
                    }
                }
            }
            SetWindowPos(
                self.hwnd,
                null_mut(),
                rect[0],
                rect[1],
                rect[2],
                rect[3],
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }

    pub fn select_all(&self){unsafe{SendMessageW(self.hwnd,EM_SETSEL,0,-1);}}
    pub fn focus(&self) {
        unsafe {
            SetFocus(self.hwnd);
        }
    }

    pub fn read_only(&self, value: bool) {
        unsafe {
            SendMessageW(self.hwnd, EM_SETREADONLY, value as usize, 0);
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            RemoveWindowSubclass(self.parent,Some(parent_proc),self.hwnd as usize);
            if !self.state.brush.get().is_null(){DeleteObject(self.state.brush.get());}
            if RemoveWindowSubclass(self.hwnd, Some(edit_proc), 1) != 0 {
                DestroyWindow(self.hwnd);
            }
            if !self.font.get().is_null() {
                DeleteObject(self.font.get());
            }
        }
    }
}
