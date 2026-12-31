use crate::errno::Errno;
use core::slice;
use core::time::Duration;

use crate::debug::{self, Level};
use crate::multiboot2::{MultibootInfo, tag_as_str};
use crate::serial::{self, SerialWriter};
use crate::user_tasks::{self, FxState, Image, UserFrame};
use crate::vm::{self, PAGE_SIZE, USER_BASE, USER_END, UserSpace, VirtualMemoryError};
use crate::{audio, audio_abi, framebuffer, fs, fs_abi, gui_abi, input, process_abi, tty};

const PAGE: u64 = PAGE_SIZE as u64;
// Userspace decoders keep per-frame scratch space on the stack.
const STACK_START: u64 = vm::STACK_START;
const ARGV_PAGE: u64 = STACK_START - 2 * PAGE; // Guard page between argv and stack.
const MAX_ARGS: usize = 64;
const POINTER_BYTES: usize = size_of::<u64>();
const MAX_IO: u64 = 4096;
const FAULT_STATUS: i64 = i64::MIN;

unsafe extern "C" {
    static builtin_user_start: u8;
    static builtin_user_end: u8;
    static user_elf_start: u8;
    static user_elf_end: u8;
    static std_elf_start: u8;
    static std_elf_end: u8;
    pub(crate) fn user_tss_init(cpu: usize, irq_top: usize);
    fn user_enter(entry: u64, stack: u64, root: u64, argc: usize, argv: u64) -> i64;
    fn user_leave(status: i64) -> !;
}

pub(crate) fn boot_examples(multiboot_info_addr: usize) {
    if !vm::enable_nx() {
        debug::log(Level::Warn, format_args!("userspace examples require NX"));
        return;
    }
    unsafe {
        user_tss_init(0, 0);
    }
    let info = unsafe { MultibootInfo::try_from_addr(multiboot_info_addr) }
        .expect("boot information has already been validated");
    let command_line = info
        .tags()
        .find(|tag| tag.typ == 1)
        .and_then(tag_as_str)
        .unwrap_or("");
    let usb_data = command_line
        .split_ascii_whitespace()
        .any(|word| word == "--usb-data");
    if usb_data
        || command_line
            .split_ascii_whitespace()
            .any(|word| word == "--data-disk")
    {
        let name = if usb_data { "USB" } else { "IDE" };
        match fs::mount_data(usb_data) {
            Ok(()) => debug::log(Level::Info, format_args!("mounted {} FAT32 at /data", name)),
            Err(error) => debug::log(
                Level::Warn,
                format_args!("{} data disk unavailable ({})", name, error),
            ),
        }
    }
    // The region index may grow the kernel heap, which retains freed blocks.
    let available = || {
        crate::mem::free_frame_count().expect("count free frames") + crate::heap::backing_frames()
    };
    let free_frames = available();
    let check_example_frames = || {
        assert_eq!(available(), free_frames, "userspace frame cleanup");
    };
    let builtin =
        unsafe { linked_bytes(&raw const builtin_user_start, &raw const builtin_user_end) };
    let builtin_status: Result<i64, VirtualMemoryError> = (|| {
        let space = UserSpace::new()?;
        space.map(USER_BASE, builtin, false, true)?;
        map_stack(&space)?;
        Ok(run(Image {
            space,
            entry: USER_BASE,
            stack: USER_END - 8,
            argc: 0,
            argv: 0,
            path: [0; 96],
        }))
    })();
    report("built-in", builtin_status.map_err(ElfError::from));

    let elf = unsafe { linked_bytes(&raw const user_elf_start, &raw const user_elf_end) };
    run_elf("ELF", elf, "hello", core::iter::empty());

    let arguments = command_line
        .split_ascii_whitespace()
        .skip_while(|&word| word != "--")
        .skip(1);
    let desktop = arguments.clone().any(|word| word == "--desktop");
    // Запускаем тест через тот же планировщик, что и рабочий стол.
    // В синхронном режиме RUN нет очереди пользовательских потоков.
    let smp_test = arguments.clone().any(|word| word == "--smp-test");
    if smp_test || arguments.clone().any(|word| word == "--thread-test") {
        check_example_frames();
        let path = b"/bin/thread-test";
        match load_image(path, core::iter::once(path.as_slice())) {
            Ok(image) if smp_test => {
                let peers = (1..12)
                    .map(|_| {
                        load_image(path, core::iter::once(path.as_slice()))
                            .unwrap_or_else(|_| panic!("SMP test ELF"))
                    })
                    .collect();
                report("smp-test", Ok(user_tasks::run_session(image, peers, true)));
            }
            Ok(image) => report(
                "thread-test",
                Ok(user_tasks::run_session(image, alloc::vec::Vec::new(), true)),
            ),
            Err(error) => debug::log(
                Level::Error,
                format_args!("thread-test failed to load ({error})"),
            ),
        }
        check_example_frames();
        return;
    }
    if desktop && framebuffer::available() {
        // The desktop services hotplug, so kernel DMA allocations can change
        // during the session independently of userspace frame ownership.
        check_example_frames();
        const PATH: &str = "/bin/desktop";
        match load_image(PATH.as_bytes(), core::iter::once(PATH.as_bytes())) {
            Ok(image) => report("desktop", Ok(user_tasks::run(image))),
            Err(error) => debug::log(
                Level::Error,
                format_args!("{PATH} could not be opened ({error})"),
            ),
        }
        return;
    }
    if arguments.clone().any(|word| word == "--gui") {
        const PATH: &str = "/bin/gui-demo";
        match load_image(PATH.as_bytes(), core::iter::once(PATH.as_bytes())) {
            Ok(image) => report("GUI", Ok(run(image))),
            Err(error) => debug::log(
                Level::Error,
                format_args!("{PATH} could not be opened ({error})"),
            ),
        }
    } else {
        let std_elf = unsafe { linked_bytes(&raw const std_elf_start, &raw const std_elf_end) };
        if desktop {
            debug::log(
                Level::Warn,
                format_args!("framebuffer unavailable, opening the serial shell"),
            );
            run_elf("std ELF", std_elf, "std-demo", core::iter::once("--shell"));
        } else {
            run_elf("std ELF", std_elf, "std-demo", arguments);
        }
    }
    check_example_frames();
}

unsafe fn linked_bytes(start: *const u8, end: *const u8) -> &'static [u8] {
    unsafe { slice::from_raw_parts(start, end.addr() - start.addr()) }
}

fn run(image: Image) -> i64 {
    let status = vm::run_direct(&image.space, || unsafe {
        user_enter(
            image.entry,
            image.stack,
            image.space.root(),
            image.argc,
            image.argv,
        )
    });
    if !fs::child_active() {
        audio::reset_process(0);
    }
    fs::reset_process();
    status
}

// Сразу нужна лишь верхняя страница стека. Остальные страницы в пределах
// зарезервированного диапазона появятся при первом обращении.
fn map_stack(space: &UserSpace) -> Result<(), VirtualMemoryError> {
    space.map(USER_END - PAGE, &[], true, false)
}

fn run_elf<'a>(label: &str, elf: &[u8], name: &'a str, arguments: impl Iterator<Item = &'a str>) {
    let result = (|| {
        let loaded = load_elf(elf.len(), &mut |at, out| {
            out.copy_from_slice(&elf[at..at + out.len()]);
            Ok(())
        })?;
        let args = core::iter::once(name).chain(arguments).map(str::as_bytes);
        Ok(run(prepare_image(loaded, args)?))
    })();
    report(label, result);
}

fn map_arguments<'a>(
    space: &UserSpace,
    arguments: impl Iterator<Item = &'a [u8]>,
) -> Result<usize, ElfError> {
    // Start with a zeroed pointer table so argv[argc] is a null pointer.
    let mut page = [0; PAGE_SIZE];
    let mut next_string = (MAX_ARGS + 1) * POINTER_BYTES;
    let mut argc = 0;
    for bytes in arguments {
        if argc == MAX_ARGS || bytes.len() >= PAGE_SIZE - next_string {
            return Err(ElfError::TooManyArguments);
        }
        let pointer = ARGV_PAGE + next_string as u64;
        let slot = argc * POINTER_BYTES;
        page[slot..slot + POINTER_BYTES].copy_from_slice(&pointer.to_le_bytes());
        page[next_string..next_string + bytes.len()].copy_from_slice(bytes);
        next_string += bytes.len() + 1;
        argc += 1;
    }
    space.map(ARGV_PAGE, &page, false, false)?;
    Ok(argc)
}

fn report(label: &str, status: Result<i64, ElfError>) {
    match status {
        Ok(FAULT_STATUS) => debug::log(Level::Error, format_args!("{label} userspace faulted")),
        Ok(code) => debug::log(
            Level::Info,
            format_args!("{label} userspace exited with status {code}"),
        ),
        Err(error) => debug::log(
            Level::Error,
            format_args!("{label} userspace failed to load: {error}"),
        ),
    }
}

pub(crate) fn abort() -> ! {
    if user_tasks::active() {
        user_tasks::exit(FAULT_STATUS);
    }
    unsafe { user_leave(FAULT_STATUS) }
}

#[unsafe(no_mangle)]
extern "C" fn user_syscall(frame: &mut UserFrame, fpu: &FxState) {
    let managed = user_tasks::active();
    if managed {
        user_tasks::enter_kernel();
    }
    let terminal = managed && user_tasks::attached_to_terminal();
    frame.rax = match frame.rax {
        0 if terminal => tty::write(frame.rdi, frame.rsi) as u64,
        0 => write(frame.rdi, frame.rsi) as u64,
        1 if managed => user_tasks::exit(i64::from(frame.rdi as i32)),
        1 => unsafe { user_leave(i64::from(frame.rdi as i32)) },
        2 => crate::timer::elapsed_nanos(),
        3 if terminal => tty::read(frame.rdi, frame.rsi) as u64,
        3 => read(frame.rdi, frame.rsi) as u64,
        4 => crate::rtc::unix_seconds().map_or(Errno::EIO.neg() as u64, |seconds| seconds),
        5 if frame.rsi < 1_000_000_000 => {
            let duration = Duration::new(frame.rdi, frame.rsi as u32);
            let deadline = crate::timer::Deadline::after(duration);
            if managed && !duration.is_zero() {
                user_tasks::sleep(frame, fpu, deadline);
            }
            deadline.wait();
            0
        }
        5 => Errno::EINVAL.neg() as u64,
        fs_abi::COPY_TO_DATA
        | fs_abi::OPEN..=fs_abi::CHDIR
        | fs_abi::WRITE..=fs_abi::SYNC_VOLUME => {
            fs::syscall(frame.rax, frame.rdi, frame.rsi, frame.rdx, frame.rcx) as u64
        }
        audio_abi::START..=audio_abi::STOP if managed || !fs::child_active() => {
            let owner = if managed {
                user_tasks::pid(false) as u32
            } else {
                0
            };
            audio::syscall(owner, frame.rax, frame.rdi, frame.rsi) as u64
        }
        audio_abi::START..=audio_abi::STOP => Errno::EOPNOTSUPP.neg() as u64,
        process_abi::RUN if !managed => {
            run_child(frame.rdi, frame.rsi, frame.rdx, frame.rcx) as u64
        }
        process_abi::RUN => Errno::EOPNOTSUPP.neg() as u64,
        process_abi::IS_TERMINAL => fs::is_terminal(frame.rdi) as u64,
        gui_abi::SHARED_CREATE if managed => user_tasks::shared_create(frame.rdi) as u64,
        gui_abi::SHARED_LOOKUP if managed => user_tasks::shared_lookup(frame.rdi, frame.rsi) as u64,
        gui_abi::SHARED_CREATE | gui_abi::SHARED_LOOKUP => Errno::EACCES.neg() as u64,
        gui_abi::DISPLAY_INFO => framebuffer::info() as u64,
        gui_abi::DISPLAY_BLIT if user_tasks::display_owner() => {
            framebuffer::blit(frame.rdi, frame.rsi, frame.rdx, frame.rcx) as u64
        }
        gui_abi::INPUT_POLL if user_tasks::display_owner() => {
            if !managed {
                crate::usb::poll_input();
            }
            input::poll(frame.rdi, frame.rsi) as u64
        }
        gui_abi::DISPLAY_BLIT | gui_abi::INPUT_POLL => Errno::EACCES.neg() as u64,
        process_abi::SPAWN if managed => program(frame.rdi, frame.rsi, frame.rdx, frame.rcx)
            .map_or_else(Errno::neg, |image| user_tasks::spawn(image, false))
            as u64,
        process_abi::SPAWN_FOREGROUND if user_tasks::compositor() => {
            program(frame.rdi, frame.rsi, frame.rdx, frame.rcx)
                .map_or_else(Errno::neg, user_tasks::spawn_foreground) as u64
        }
        process_abi::TTY_SPAWN if user_tasks::compositor() => {
            program(frame.rdi, frame.rsi, frame.rdx, frame.rcx)
                .map_or_else(Errno::neg, |image| user_tasks::spawn(image, true)) as u64
        }
        process_abi::TTY_INPUT if user_tasks::compositor() => {
            tty::feed(frame.rdi, frame.rsi) as u64
        }
        process_abi::TTY_OUTPUT if user_tasks::compositor() => {
            tty::drain(frame.rdi, frame.rsi) as u64
        }
        process_abi::MMAP => {
            vm::with_active_space(|s| s.mmap(frame.rdi, frame.rsi, frame.rdx, frame.rcx))
                .unwrap_or_else(|e| e.neg() as u64)
        }
        process_abi::MUNMAP => vm::with_active_space(|s| s.munmap(frame.rdi, frame.rsi))
            .map_or_else(|e| e.neg() as u64, |()| 0),
        process_abi::CPU_COUNT => crate::smp::online_count().max(1) as u64,
        process_abi::THREAD_START..=process_abi::THREAD_SLOT if managed => {
            user_tasks::thread_call(frame, fpu) as u64
        }
        process_abi::SNAPSHOT if managed => user_tasks::snapshot(frame.rdi, frame.rsi) as u64,
        process_abi::PCI_LIST if managed => user_tasks::pci_list(frame.rdi, frame.rsi) as u64,
        process_abi::TERMINATE if managed => user_tasks::terminate(frame.rdi) as u64,
        process_abi::WAIT if managed => user_tasks::wait(frame, fpu) as u64,
        process_abi::GETPID if managed => user_tasks::pid(false) as u64,
        process_abi::GETPPID if managed => user_tasks::pid(true) as u64,
        process_abi::IPC_SEND if managed => {
            user_tasks::send(frame.rdi, frame.rsi, frame.rdx) as u64
        }
        process_abi::IPC_RECEIVE if managed => user_tasks::receive(frame, fpu) as u64,
        _ => Errno::ENOSYS.neg() as u64,
    };
    if managed {
        user_tasks::leave_kernel();
    }
}

fn run_child(path: u64, path_len: u64, args: u64, args_len: u64) -> i64 {
    let result = (|| {
        if !fs::can_run_child() {
            return Err(Errno::EOPNOTSUPP);
        }
        let image = program(path, path_len, args, args_len)?;

        fs::begin_child();
        let status = run(image);
        Ok(if status == FAULT_STATUS {
            process_abi::RUN_FAULT as i64
        } else {
            i64::from(status as u32)
        })
    })();
    result.unwrap_or_else(Errno::neg)
}

fn program(path: u64, path_len: u64, args: u64, args_len: u64) -> Result<Image, Errno> {
    if args_len > process_abi::MAX_ARGUMENT_BYTES as u64 {
        return Err(Errno::E2BIG);
    }
    fs::with_input(path, path_len, |path| {
        fs::with_input(args, args_len, |args| {
            if !args.is_empty() && !args.ends_with(&[0]) {
                return Err(Errno::EINVAL);
            }
            let arguments = args
                .split_inclusive(|&byte| byte == 0)
                .map(|arg| &arg[..arg.len() - 1]);
            load_image(path, core::iter::once(path).chain(arguments))
        })
    })
}

fn load_image<'a>(path: &[u8], arguments: impl Iterator<Item = &'a [u8]>) -> Result<Image, Errno> {
    let loaded = fs::with_executable(path, |size, read| {
        load_elf(size, read).map_err(ElfError::errno)
    })?;
    let mut image = prepare_image(loaded, arguments).map_err(ElfError::errno)?;
    let len = path.len().min(image.path.len() - 1);
    image.path[..len].copy_from_slice(&path[..len]);
    Ok(image)
}

fn prepare_image<'a>(
    (space, entry): (UserSpace, u64),
    arguments: impl Iterator<Item = &'a [u8]>,
) -> Result<Image, ElfError> {
    let argc = map_arguments(&space, arguments)?;
    map_stack(&space)?;
    Ok(Image {
        space,
        entry,
        stack: USER_END - 8,
        argc,
        argv: ARGV_PAGE,
        path: [0; 96],
    })
}

fn write(address: u64, length: u64) -> i64 {
    if length > MAX_IO {
        return Errno::EINVAL.neg();
    }
    if length == 0 {
        return 0;
    }
    if !vm::user_buffer(address, length, false) {
        return Errno::EFAULT.neg();
    }
    let bytes = unsafe { slice::from_raw_parts(address as *const u8, length as usize) };
    let mut serial = SerialWriter;
    for &byte in bytes {
        if byte == b'\n' {
            serial.write_byte(b'\r');
        }
        serial.write_byte(byte);
    }
    length as i64
}

fn read(address: u64, length: u64) -> i64 {
    if length > MAX_IO {
        return Errno::EINVAL.neg();
    }
    if length == 0 {
        return 0;
    }
    if !vm::user_buffer(address, length, true) {
        return Errno::EFAULT.neg();
    }
    let bytes = unsafe { slice::from_raw_parts_mut(address as *mut u8, length as usize) };
    let mut count = 0;
    for destination in bytes {
        let Some(byte) = serial::try_read_byte() else {
            break;
        };
        *destination = byte;
        count += 1;
    }
    if count == 0 {
        Errno::EAGAIN.neg()
    } else {
        count
    }
}

enum ElfError {
    Io(Errno),
    InvalidImage,
    TooManyArguments,
    UnsupportedImage,
    Memory(VirtualMemoryError),
}

impl ElfError {
    fn errno(self) -> Errno {
        match self {
            Self::Io(code) => code,
            Self::TooManyArguments => Errno::E2BIG,
            Self::Memory(VirtualMemoryError::PhysicalMemory(
                crate::mem::FrameAllocatorError::OutOfMemory,
            )) => Errno::ENOMEM,
            Self::Memory(_) => Errno::ENOEXEC,
            Self::InvalidImage | Self::UnsupportedImage => Errno::ENOEXEC,
        }
    }
}

impl From<VirtualMemoryError> for ElfError {
    fn from(error: VirtualMemoryError) -> Self {
        Self::Memory(error)
    }
}

impl core::fmt::Display for ElfError {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Io(code) => write!(formatter, "ELF read error {code}"),
            Self::TooManyArguments => {
                formatter.write_str("argument list exceeds one page or 64 entries")
            }
            Self::InvalidImage => formatter.write_str("invalid ELF image"),
            Self::UnsupportedImage => formatter.write_str("unsupported ELF image"),
            Self::Memory(error) => write!(formatter, "{error:?}"),
        }
    }
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], ElfError> {
    bytes
        .get(offset..offset + N)
        .and_then(|value| value.try_into().ok())
        .ok_or(ElfError::InvalidImage)
}

fn load_elf(
    size: usize,
    read: &mut dyn FnMut(usize, &mut [u8]) -> Result<(), Errno>,
) -> Result<(UserSpace, u64), ElfError> {
    if size < 64 {
        return Err(ElfError::InvalidImage);
    }
    let bytes = &mut [0; 64];
    read(0, bytes).map_err(ElfError::Io)?;
    if field::<7>(bytes, 0)? != *b"\x7fELF\x02\x01\x01"
        || u16::from_le_bytes(field(bytes, 16)?) != 2
        || u16::from_le_bytes(field(bytes, 18)?) != 62
        || u32::from_le_bytes(field(bytes, 20)?) != 1
        || u16::from_le_bytes(field(bytes, 52)?) != 64
        || u16::from_le_bytes(field(bytes, 54)?) != 56
    {
        return Err(ElfError::UnsupportedImage);
    }
    let entry = u64::from_le_bytes(field(bytes, 24)?);
    let headers = u64::from_le_bytes(field(bytes, 32)?) as usize;
    let count = usize::from(u16::from_le_bytes(field(bytes, 56)?));
    let headers_end = headers
        .checked_add(count * 56)
        .ok_or(ElfError::InvalidImage)?;
    if headers_end > size {
        return Err(ElfError::InvalidImage);
    }
    let space = UserSpace::new()?;
    let mut valid_entry = false;
    let mut page = [0; PAGE_SIZE];
    for at in (headers..headers_end).step_by(56) {
        let header = &mut [0; 56];
        read(at, header).map_err(ElfError::Io)?;
        match u32::from_le_bytes(field(header, 0)?) {
            2 | 3 | 7 => return Err(ElfError::UnsupportedImage), // Dynamic linking, interpreter, TLS.
            1 => {}
            _ => continue,
        }
        let flags = u32::from_le_bytes(field(header, 4)?);
        let executable = flags & 1 != 0;
        let writable = flags & 2 != 0;
        let offset = u64::from_le_bytes(field(header, 8)?) as usize;
        let start = u64::from_le_bytes(field(header, 16)?);
        let file_size = u64::from_le_bytes(field(header, 32)?) as usize;
        let memory_size = u64::from_le_bytes(field(header, 40)?);
        let alignment = u64::from_le_bytes(field(header, 48)?);
        if alignment > 1
            && (!alignment.is_power_of_two() || start % alignment != offset as u64 % alignment)
        {
            return Err(ElfError::InvalidImage);
        }
        let end = start
            .checked_add(memory_size)
            .ok_or(ElfError::InvalidImage)?;
        if flags & !7 != 0
            || flags & 4 == 0
            || writable && executable
            || start % PAGE != 0
            || offset % PAGE_SIZE != 0
            || start < USER_BASE
            || end > vm::MMAP_BASE
            || file_size as u64 > memory_size
        {
            return Err(ElfError::UnsupportedImage);
        }
        let file_end = offset
            .checked_add(file_size)
            .ok_or(ElfError::InvalidImage)?;
        if file_end > size {
            return Err(ElfError::InvalidImage);
        }
        for address in (start..end).step_by(PAGE_SIZE) {
            let relative = (address - start) as usize;
            // Сегмент в памяти может быть длиннее данных в ELF. Передаём только
            // байты из файла, а нулевой хвост страницы и секцию BSS обеспечивает UserSpace::map.
            let len = file_size.saturating_sub(relative).min(PAGE_SIZE);
            let page_contents = &mut page[..len];
            if len != 0 {
                read(offset + relative, page_contents).map_err(ElfError::Io)?;
            }
            space.map(address, page_contents, writable, executable)?;
        }
        // Точка входа должна указывать на загруженные из файла инструкции.
        // Попадания в нулевой хвост исполняемого сегмента недостаточно.
        valid_entry |= executable && (start..start + file_size as u64).contains(&entry);
    }
    if !valid_entry {
        return Err(ElfError::InvalidImage);
    }
    Ok((space, entry))
}
