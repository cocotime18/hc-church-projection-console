//! 全局热键（P7-6）：`Alt+1~9` 按段落 `no` 跳转——控制台不在前台也生效。
//!
//! 实现：独立线程 `RegisterHotKey(NULL, id, MOD_ALT|MOD_NOREPEAT, '1'..'9')` + `GetMessageW` 消息循环；
//! 收到 `WM_HOTKEY` 把数字 1~9 发给 UI；`Hotkeys` 被 Drop 时 `PostThreadMessageW(WM_QUIT)` 退出循环并注销。
//! 安全封装：`hc-console-ui`（forbid unsafe）直接用 [`spawn_alt_digits`]。

use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_NOREPEAT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_HOTKEY, WM_QUIT,
};

/// 热键线程守卫：Drop = 发 `WM_QUIT` + join（线程里注销已注册的热键）。
pub struct Hotkeys {
    tid: u32,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        if self.tid != 0 {
            // SAFETY: tid 为热键线程的线程 id（已 PeekMessage 建立消息队列）；WM_QUIT 让 GetMessageW 返回 0。
            unsafe {
                let _ = PostThreadMessageW(self.tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// 注册全局热键 `Alt+1..=9`。返回 `(守卫, 接收端, 成功注册个数)`；
/// 成功个数为 0（全被别的程序占用 / 注册失败）时调用方可退回窗口内键处理。
pub fn spawn_alt_digits() -> (Hotkeys, Receiver<u8>, usize) {
    let (tx, rx) = mpsc::channel::<u8>();
    let (ready_tx, ready_rx) = mpsc::channel::<(u32, usize)>();
    let thread = std::thread::Builder::new()
        .name("hc-hotkeys".into())
        .spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: 在当前线程建消息队列（PM_NOREMOVE 不会取走消息）。
            let _ = unsafe { PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_NOREMOVE) };
            // SAFETY: 无前置条件。
            let tid = unsafe { GetCurrentThreadId() };
            let mut registered: Vec<i32> = Vec::new();
            let mods = HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0);
            for n in 1..=9u32 {
                // SAFETY: hwnd=NULL → 热键消息投递到本线程消息队列；vk = '1'..'9'。
                if unsafe { RegisterHotKey(HWND::default(), n as i32, mods, 0x30 + n) }.is_ok() {
                    registered.push(n as i32);
                }
            }
            let _ = ready_tx.send((tid, registered.len()));
            loop {
                // SAFETY: msg 为本地可写缓冲；hwnd=NULL 取本线程消息；返回 0 表示 WM_QUIT。
                let r = unsafe { GetMessageW(&mut msg, HWND::default(), 0, 0) };
                if r.0 <= 0 {
                    break;
                }
                if msg.message == WM_HOTKEY {
                    let id = msg.wParam.0 as u32;
                    if (1..=9).contains(&id) && tx.send(id as u8).is_err() {
                        break;
                    }
                }
            }
            for id in registered {
                // SAFETY: id 为本线程注册成功的热键 id。
                unsafe {
                    let _ = UnregisterHotKey(HWND::default(), id);
                }
            }
        })
        .ok();
    let (tid, registered) = ready_rx.recv().unwrap_or((0, 0));
    (Hotkeys { tid, thread }, rx, registered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn spawn_and_drop_without_panic() {
        let (hk, rx, registered) = spawn_alt_digits();
        eprintln!("[hotkeys] 注册 Alt+1~9 成功 {registered}/9");
        assert!(registered <= 9);
        // 没按键时接收端应为空
        assert!(rx.recv_timeout(Duration::from_millis(30)).is_err());
        drop(hk); // WM_QUIT + join + 注销，不应卡死
    }
}
