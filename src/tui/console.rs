use std::io::{self, Write};

#[cfg(windows)]
use windows_sys::Win32::System::Console::{
    ENABLE_EXTENDED_FLAGS, ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_OUTPUT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleMode,
};

/// Saves Windows console modes, disables `ENABLE_QUICK_EDIT_MODE` so mouse clicks
/// never freeze the TUI, and enables VT processing + mouse input.
pub struct ConsoleGuard {
    #[cfg(windows)]
    in_mode: Option<u32>,
    #[cfg(windows)]
    out_mode: Option<u32>,
}

#[cfg(windows)]
const ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;

impl ConsoleGuard {
    pub fn enter() -> Self {
        #[cfg(windows)]
        {
            // SAFETY: Win32 console handle queries and mode updates on valid standard handles;
            // `im`/`om` are initialized stack locals passed by mutable pointer.
            let (in_mode, out_mode) = unsafe {
                let h_in = GetStdHandle(STD_INPUT_HANDLE);
                let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
                let mut im = 0u32;
                let mut om = 0u32;
                let has_in = GetConsoleMode(h_in, &mut im) != 0;
                let has_out = GetConsoleMode(h_out, &mut om) != 0;
                if has_in {
                    let target =
                        (im & !ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS | ENABLE_MOUSE_INPUT;
                    let _ = SetConsoleMode(h_in, target);
                }
                if has_out {
                    let target = om | ENABLE_VIRTUAL_TERMINAL_PROCESSING | ENABLE_PROCESSED_OUTPUT;
                    let _ = SetConsoleMode(h_out, target);
                }
                (has_in.then_some(im), has_out.then_some(om))
            };
            Self { in_mode, out_mode }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }

    /// Re-asserts VT + mouse + QuickEdit-off modes (mitigates WT 1.21+ #19674 & child exits).
    pub fn reassert(&self) {
        #[cfg(windows)]
        // SAFETY: Queries and updates standard console handles using initialized stack locals.
        unsafe {
            let h_in = GetStdHandle(STD_INPUT_HANDLE);
            let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut im = 0u32;
            if GetConsoleMode(h_in, &mut im) != 0 {
                let _ = SetConsoleMode(
                    h_in,
                    (im & !ENABLE_QUICK_EDIT_MODE) | ENABLE_EXTENDED_FLAGS | ENABLE_MOUSE_INPUT,
                );
            }
            let mut om = 0u32;
            if GetConsoleMode(h_out, &mut om) != 0 {
                let _ = SetConsoleMode(
                    h_out,
                    om | ENABLE_VIRTUAL_TERMINAL_PROCESSING | ENABLE_PROCESSED_OUTPUT,
                );
            }
        }
    }
}

impl Drop for ConsoleGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: Restores the exact console modes previously read from standard handles.
        unsafe {
            if let Some(im) = self.in_mode {
                let _ = SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), im);
            }
            if let Some(om) = self.out_mode {
                let _ = SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), om);
            }
        }
    }
}

/// DEC Mode 2026 Synchronized Output brackets (flicker-free in Windows Terminal 1.25+;
/// safely ignored by legacy conhost.exe).
pub fn begin_sync(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"\x1b[?2026h")
}

pub fn end_sync(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"\x1b[?2026l")?;
    out.flush()
}

/// Sets terminal viewport background via OSC 11 so outer cell padding blends seamlessly
/// into the obsidian canvas (ignored by legacy conhost.exe).
pub fn set_viewport_bg(out: &mut impl Write, hex: &str) -> io::Result<()> {
    write!(out, "\x1b]11;{hex}\x07")?;
    out.flush()
}

/// Resets terminal viewport background to user default via OSC 111.
pub fn reset_viewport_bg(out: &mut impl Write) -> io::Result<()> {
    out.write_all(b"\x1b]111\x07")?;
    out.flush()
}
