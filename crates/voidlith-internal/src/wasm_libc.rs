use std::alloc::{GlobalAlloc, Layout};
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Once;
use web_time::{Instant, SystemTime, UNIX_EPOCH};

unsafe extern "C" {
    /// Written by the linker: runs every static constructor in the module.
    fn __wasm_call_ctors();
    fn posix_memalign(out: *mut *mut c_void, align: usize, size: usize) -> i32;
    fn free(ptr: *mut c_void);
}

/// Referencing `__wasm_call_ctors` here stops wasm-ld from wrapping every export of the
/// module in a constructor call and a destructor call, which it does when no object
/// references it (lld's wasm/Writer.cpp, createCommandExportWrappers).
pub(crate) fn start() {
    static STARTED: Once = Once::new();
    // SAFETY: the linker defines the function in every module, and `Once` keeps the
    // constructors from running twice.
    STARTED.call_once(|| unsafe { __wasm_call_ctors() });
}

/// Rust takes its memory from the C library, so the two do not each manage the module's
/// one linear memory.
struct LibcAlloc;

unsafe impl GlobalAlloc for LibcAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: `ptr` is a valid place for the result, and the alignment is a power of
        // two no smaller than a pointer, as `posix_memalign` requires.
        if unsafe { posix_memalign(&mut ptr, layout.align().max(size_of::<usize>()), layout.size()) } != 0 {
            return std::ptr::null_mut();
        }
        ptr.cast()
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
        // SAFETY: `ptr` came from `alloc` above, so from `posix_memalign`.
        unsafe { free(ptr.cast()) };
    }
}

#[global_allocator]
static ALLOCATOR: LibcAlloc = LibcAlloc;

// wasi-libc declares each WASI call as an import from `wasi_snapshot_preview1` under the
// link name `__imported_wasi_snapshot_preview1_<call>`, so a function defined under that
// name takes the import's place when the module is linked.

const OK: i32 = 0;
const BAD_FILE: i32 = 8;
const NOT_SEEKABLE: i32 = 70;

const REALTIME_CLOCK: i32 = 0;

const STDOUT: i32 = 1;
const STDERR: i32 = 2;

/// WASI's `filetype` of a terminal. wasi-libc line-buffers a standard stream whose
/// descriptor reports this type without the seek or tell rights.
const CHARACTER_DEVICE: u8 = 2;

#[repr(C)]
struct Fdstat {
    filetype: u8,
    flags: u16,
    rights_base: u64,
    rights_inheriting: u64,
}

#[repr(C)]
struct Iovec {
    buf: *const u8,
    len: usize,
}

thread_local! {
    static UNFINISHED_LINES: [RefCell<Vec<u8>>; 2] = const { [RefCell::new(Vec::new()), RefCell::new(Vec::new())] };
    static STARTED_AT: Instant = Instant::now();
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __imported_wasi_snapshot_preview1_environ_sizes_get(count: *mut usize, bytes: *mut usize) -> i32 {
    // SAFETY: the C library passes two places to write a size to.
    unsafe {
        count.write(0);
        bytes.write(0);
    }
    OK
}

#[unsafe(no_mangle)]
extern "C" fn __imported_wasi_snapshot_preview1_environ_get(_environ: *mut *mut u8, _buf: *mut u8) -> i32 {
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __imported_wasi_snapshot_preview1_clock_time_get(clock: i32, _precision: i64, time: *mut u64) -> i32 {
    let elapsed = if clock == REALTIME_CLOCK { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default() } else { STARTED_AT.with(Instant::elapsed) };
    // SAFETY: the C library passes a place to write the time to.
    unsafe { time.write(elapsed.as_nanos() as u64) };
    OK
}

#[unsafe(no_mangle)]
extern "C" fn __imported_wasi_snapshot_preview1_fd_close(fd: i32) -> i32 {
    if (0..=STDERR).contains(&fd) { OK } else { BAD_FILE }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __imported_wasi_snapshot_preview1_fd_fdstat_get(fd: i32, stat: *mut Fdstat) -> i32 {
    if !(0..=STDERR).contains(&fd) {
        return BAD_FILE;
    }
    // SAFETY: the C library passes a place to write the answer to.
    unsafe { stat.write(Fdstat { filetype: CHARACTER_DEVICE, flags: 0, rights_base: 0, rights_inheriting: 0 }) };
    OK
}

#[unsafe(no_mangle)]
extern "C" fn __imported_wasi_snapshot_preview1_fd_seek(_fd: i32, _offset: i64, _whence: i32, _new_offset: *mut u64) -> i32 {
    NOT_SEEKABLE
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __imported_wasi_snapshot_preview1_fd_write(fd: i32, iovs: *const Iovec, iovs_len: usize, written: *mut usize) -> i32 {
    if fd != STDOUT && fd != STDERR {
        return BAD_FILE;
    }
    // SAFETY: the C library passes `iovs_len` buffers, each `len` bytes it owns for the call.
    let parts = unsafe { std::slice::from_raw_parts(iovs, iovs_len) }.iter().map(|part| unsafe { std::slice::from_raw_parts(part.buf, part.len) });
    let mut total = 0;
    UNFINISHED_LINES.with(|lines| {
        let mut line = lines[(fd - STDOUT) as usize].borrow_mut();
        for part in parts {
            total += part.len();
            line.extend_from_slice(part);
        }
        while let Some(end) = line.iter().position(|&b| b == b'\n') {
            let text = String::from_utf8_lossy(&line[..end]).into_owned();
            line.drain(..=end);
            if fd == STDOUT { web_sys::console::log_1(&text.into()) } else { web_sys::console::error_1(&text.into()) }
        }
    });
    // SAFETY: the C library passes a place to write the count to.
    unsafe { written.write(total) };
    OK
}

#[unsafe(no_mangle)]
extern "C" fn __imported_wasi_snapshot_preview1_proc_exit(code: i32) -> ! {
    panic!("the C library ended the program with exit code {code}");
}
