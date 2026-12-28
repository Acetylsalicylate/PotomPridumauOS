use crate::vga::{VGA_HEIGHT, VgaWriter};

static mut LEFT_SHIFT: bool = false;
static mut RIGHT_SHIFT: bool = false;
static mut LEFT_ALT: bool = false;
static mut RIGHT_ALT: bool = false;
static mut RUSSIAN: bool = false;
static mut LAYOUT_CHORD: bool = false;
static mut LEFT_CTRL: bool = false;
static mut RIGHT_CTRL: bool = false;
static mut CAPS_LOCK: bool = false;
static mut CAPS_HELD: bool = false;
static mut EXTENDED_SCANCODE: bool = false;
static mut PAUSE_BYTES: u8 = 0;

const SCANCODE_TO_ASCII: [u8; 128] = {
    let mut table = [0u8; 128];
    table[0x02] = b'1'; table[0x03] = b'2'; table[0x04] = b'3';
    table[0x05] = b'4'; table[0x06] = b'5'; table[0x07] = b'6';
    table[0x08] = b'7'; table[0x09] = b'8'; table[0x0A] = b'9';
    table[0x0B] = b'0'; table[0x0C] = b'-'; table[0x0D] = b'=';
    table[0x0E] = 0x08; table[0x0F] = b'\t';
    table[0x10] = b'q'; table[0x11] = b'w'; table[0x12] = b'e';
    table[0x13] = b'r'; table[0x14] = b't'; table[0x15] = b'y';
    table[0x16] = b'u'; table[0x17] = b'i'; table[0x18] = b'o';
    table[0x19] = b'p'; table[0x1A] = b'['; table[0x1B] = b']';
    table[0x1C] = b'\n';
    table[0x1E] = b'a'; table[0x1F] = b's'; table[0x20] = b'd';
    table[0x21] = b'f'; table[0x22] = b'g'; table[0x23] = b'h';
    table[0x24] = b'j'; table[0x25] = b'k'; table[0x26] = b'l';
    table[0x27] = b';'; table[0x28] = b'\''; table[0x29] = b'`';
    table[0x2B] = b'\\';
    table[0x2C] = b'z'; table[0x2D] = b'x'; table[0x2E] = b'c';
    table[0x2F] = b'v'; table[0x30] = b'b'; table[0x31] = b'n';
    table[0x32] = b'm'; table[0x33] = b','; table[0x34] = b'.';
    table[0x35] = b'/'; table[0x39] = b' ';
    table
};

const SCANCODE_TO_ASCII_SHIFTED: [u8; 128] = {
    let mut table = [0u8; 128];
    table[0x02] = b'!'; table[0x03] = b'@'; table[0x04] = b'#';
    table[0x05] = b'$'; table[0x06] = b'%'; table[0x07] = b'^';
    table[0x08] = b'&'; table[0x09] = b'*'; table[0x0A] = b'(';
    table[0x0B] = b')'; table[0x0C] = b'_'; table[0x0D] = b'+';
    table[0x0E] = 0x08; table[0x0F] = b'\t';
    table[0x10] = b'Q'; table[0x11] = b'W'; table[0x12] = b'E';
    table[0x13] = b'R'; table[0x14] = b'T'; table[0x15] = b'Y';
    table[0x16] = b'U'; table[0x17] = b'I'; table[0x18] = b'O';
    table[0x19] = b'P'; table[0x1A] = b'{'; table[0x1B] = b'}';
    table[0x1C] = b'\n';
    table[0x1E] = b'A'; table[0x1F] = b'S'; table[0x20] = b'D';
    table[0x21] = b'F'; table[0x22] = b'G'; table[0x23] = b'H';
    table[0x24] = b'J'; table[0x25] = b'K'; table[0x26] = b'L';
    table[0x27] = b':'; table[0x28] = b'"'; table[0x29] = b'~';
    table[0x2B] = b'|';
    table[0x2C] = b'Z'; table[0x2D] = b'X'; table[0x2E] = b'C';
    table[0x2F] = b'V'; table[0x30] = b'B'; table[0x31] = b'N';
    table[0x32] = b'M'; table[0x33] = b'<'; table[0x34] = b'>';
    table[0x35] = b'?'; table[0x39] = b' ';
    table
};

fn is_alpha_scancode(scancode: u8) -> bool {
    matches!(scancode, 0x10..=0x19 | 0x1E..=0x26 | 0x2C..=0x32)
}

fn scancode_to_char(scancode: u8) -> Option<u8> {
    if scancode >= 128 {
        return None;
    }
    let shift_held = unsafe { LEFT_SHIFT || RIGHT_SHIFT };
    let caps = unsafe { CAPS_LOCK };
    let ch = if is_alpha_scancode(scancode) {
        if shift_held ^ caps {
            SCANCODE_TO_ASCII_SHIFTED[scancode as usize]
        } else {
            SCANCODE_TO_ASCII[scancode as usize]
        }
    } else if shift_held {
        SCANCODE_TO_ASCII_SHIFTED[scancode as usize]
    } else {
        SCANCODE_TO_ASCII[scancode as usize]
    };
    if ch == 0 { None } else { Some(ch) }
}

fn russian(key: u8) -> Option<char> {
    const TOP: [char; 12] = ['й','ц','у','к','е','н','г','ш','щ','з','х','ъ'];
    const MIDDLE: [char; 11] = ['ф','ы','в','а','п','р','о','л','д','ж','э'];
    const BOTTOM: [char; 9] = ['я','ч','с','м','и','т','ь','б','ю'];
    let shifted = unsafe { LEFT_SHIFT || RIGHT_SHIFT };
    let letter = match key {
        0x10..=0x1b => TOP[(key - 0x10) as usize],
        0x1e..=0x28 => MIDDLE[(key - 0x1e) as usize],
        0x2c..=0x34 => BOTTOM[(key - 0x2c) as usize],
        0x29 => 'ё',
        0x35 => return Some(if shifted { ',' } else { '.' }),
        _ => return None,
    };
    if shifted ^ unsafe { CAPS_LOCK } {
        letter.to_uppercase().next()
    } else {
        Some(letter)
    }
}

struct UnsafeVga {
    inner: core::cell::UnsafeCell<Option<VgaWriter>>,
}

unsafe impl Sync for UnsafeVga {}

impl UnsafeVga {
    const fn new() -> Self {
        Self { inner: core::cell::UnsafeCell::new(None) }
    }

    unsafe fn set(&self, vga: VgaWriter) {
        unsafe { *self.inner.get() = Some(vga) };
    }

    unsafe fn get(&self) -> &mut VgaWriter {
        unsafe { (*self.inner.get()).as_mut().unwrap() }
    }
}

static GLOBAL_VGA: UnsafeVga = UnsafeVga::new();

pub unsafe fn set_vga(vga: VgaWriter) {
    unsafe { GLOBAL_VGA.set(vga) }
}

pub(crate) fn scancode(scancode: u8) {
    unsafe {
        if PAUSE_BYTES != 0 {
            PAUSE_BYTES -= 1;
            return;
        }
        if scancode == 0xe1 {
            // The Pause sequence has no separate break code.
            PAUSE_BYTES = 5;
            return;
        }
    }
    if scancode == 0xE0 {
        unsafe { EXTENDED_SCANCODE = true };
        return;
    }

    let extended = unsafe {
        let extended = EXTENDED_SCANCODE;
        EXTENDED_SCANCODE = false;
        extended
    };
    self::key(scancode, extended);
}

pub(crate) fn key(scancode: u8, extended: bool) {
    static LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    let _guard = crate::smp::lock(&LOCK);
    let pressed = scancode & 0x80 == 0;
    let key = scancode & 0x7f;
    unsafe {
        match (extended, key) {
            (false, 0x2a) => LEFT_SHIFT = pressed,
            (false, 0x36) => RIGHT_SHIFT = pressed,
            (false, 0x38) => LEFT_ALT = pressed,
            (true, 0x38) => RIGHT_ALT = pressed,
            (false, 0x1d) => LEFT_CTRL = pressed,
            (true, 0x1d) => RIGHT_CTRL = pressed,
            (false, 0x3a) => {
                if pressed && !CAPS_HELD {
                    CAPS_LOCK = !CAPS_LOCK;
                }
                CAPS_HELD = pressed;
            }
            _ => {}
        }
    }
    unsafe {
        let chord = (LEFT_ALT || RIGHT_ALT) && (LEFT_SHIFT || RIGHT_SHIFT);
        if chord && !LAYOUT_CHORD {
            RUSSIAN = !RUSSIAN;
        }
        LAYOUT_CHORD = chord;
    }
    let ascii = if !pressed {
        None
    } else if !extended {
        scancode_to_char(key)
    } else {
        match key {
            0x1c => Some(b'\n'),
            0x35 => Some(b'/'),
            _ => None,
        }
    };
    let text = if unsafe { LEFT_CTRL || RIGHT_CTRL } {
        ascii.filter(u8::is_ascii_alphabetic).map(|byte| char::from(byte & 0x1f))
    } else if pressed && !extended && unsafe { RUSSIAN } {
        russian(key).or_else(|| ascii.map(char::from))
    } else {
        ascii.map(char::from)
    };
    if crate::input::key(scancode, extended, text) {
        return;
    }
    if extended {
        if scancode & 0x80 == 0 {
            let vga = unsafe { GLOBAL_VGA.get() };
            match scancode {
                0x49 => vga.scroll_history_up(VGA_HEIGHT - 1),
                0x51 => vga.scroll_history_down(VGA_HEIGHT - 1),
                _ => {}
            }
        }
        return;
    }

    if let Some(ch) = ascii {
        let vga = unsafe { GLOBAL_VGA.get() };
        vga.write_byte(ch);
        vga.update_cursor();
    }
}
