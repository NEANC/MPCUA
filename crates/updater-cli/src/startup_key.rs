use std::{io, os::windows::io::AsRawHandle};
use windows_sys::Win32::{
    System::Console::{INPUT_RECORD, KEY_EVENT, ReadConsoleInputW},
    UI::Input::KeyboardAndMouse::*,
};

/// 窗口获取焦点时可能收到单独的 Shift，修饰键和输入法控制事件不代表确认。
fn confirms(vk: u16, ch: u16) -> bool {
    match vk {
        0 | VK_PACKET => ch != 0,
        VK_SHIFT
        | VK_CONTROL
        | VK_MENU
        | VK_LSHIFT..=VK_RMENU
        | VK_LWIN
        | VK_RWIN
        | VK_PROCESSKEY
        | VK_IME_ON
        | VK_IME_OFF => false,
        _ => true,
    }
}

/// 等待实际按下的按键，保留方向键、功能键等没有字符的按键。
pub fn wait() -> io::Result<()> {
    let input = io::stdin();
    let mut event = INPUT_RECORD::default();
    let mut count = 0;
    loop {
        // SAFETY: 标准输入在调用期间有效，缓冲区可容纳一条输入记录。
        if unsafe { ReadConsoleInputW(input.as_raw_handle(), &mut event, 1, &mut count) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if event.EventType == KEY_EVENT as u16 {
            // SAFETY: 已确认事件为键盘输入，W 版本的接口提供 UTF-16 字符。
            let key = unsafe { event.Event.KeyEvent };
            if key.bKeyDown != 0 && confirms(key.wVirtualKeyCode, unsafe { key.uChar.UnicodeChar })
            {
                return Ok(());
            }
        }
    }
}

/// 启动时的 Shift 或空记录不能关闭窗口，正常的单次按键可以。
#[test]
fn startup_confirmation_keys() {
    for vk in [VK_SHIFT, VK_RSHIFT, VK_CONTROL, VK_MENU, VK_PROCESSKEY, 0] {
        assert!(!confirms(vk, 0));
    }
    for vk in [VK_RETURN, VK_SPACE, VK_UP, VK_F1, VK_ESCAPE] {
        assert!(confirms(vk, 0));
    }
    assert!(confirms(0, b'a' as u16));
}
