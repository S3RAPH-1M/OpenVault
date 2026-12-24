//! Runs the mod against a mock host whose "title" is a zeroed buffer, like the Windows plugin's own
//! tests. The mock title functions use the Win64 calling convention, as the real ones do.

use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicU8, AtomicUsize};

use pengvin_mod::hooks::{GuardedFn, MemoryApi, MemoryExtApi, ScriptObserverFn};
use pengvin_mod::{ABI_VERSION, HostApi, Utf8};

use super::*;

const IMAGE_LEN: usize = 0x0B06_D000;
const VAULT: u64 = 0x88F8_E777_9331_7CE0;

unsafe extern "C" fn read(addr: usize, out: *mut u8, len: usize) -> bool {
    unsafe { std::ptr::copy_nonoverlapping(addr as *const u8, out, len) };
    true
}
unsafe extern "C" fn write(addr: usize, data: *const u8, len: usize) -> bool {
    unsafe { std::ptr::copy_nonoverlapping(data, addr as *mut u8, len) };
    true
}
extern "C" fn is_readable(addr: usize, _len: usize) -> bool {
    addr >= 0x10000
}
unsafe extern "C" fn find_pattern(_: usize, _: usize, _: Utf8) -> usize {
    0
}
unsafe extern "C" fn call_win64(f: usize, args: *const u64, n: usize, rax: *mut u64, _: *mut u32) -> bool {
    let a = |i: usize| if i < n { unsafe { *args.add(i) } } else { 0 };
    let f: unsafe extern "win64" fn(u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(f) };
    unsafe { *rax = f(a(0), a(1), a(2), a(3)) };
    true
}
extern "C" fn zero_usize() -> usize {
    0
}
extern "C" fn zero_u32() -> u32 {
    0
}
unsafe extern "C" fn run_guarded(_: usize, f: GuardedFn, arg: usize, _: *mut u32, _: *mut usize) -> bool {
    unsafe { f(arg) };
    true
}
unsafe extern "C" fn script_thread(_: usize) -> usize {
    0
}
unsafe extern "C" fn observe(_: usize, _: Option<ScriptObserverFn>, _: usize) -> u64 {
    0
}
unsafe extern "C" fn unobserve(_: usize, _: u64) -> bool {
    false
}
unsafe extern "C" fn patch_live(_: usize, addr: usize, expected: *const u8, new: *const u8, len: usize) -> bool {
    let at = addr as *mut u8;
    let matches = expected.is_null()
        || unsafe { std::slice::from_raw_parts(at, len) == std::slice::from_raw_parts(expected, len) };
    if matches {
        unsafe { std::ptr::copy_nonoverlapping(new, at, len) };
    }
    matches
}
unsafe extern "C" fn output_size(_: usize, _: *mut u32, _: *mut u32) {}
unsafe extern "C" fn log(_: usize, _: u8, _: Utf8) {}

/// A mod on a mock host. Only the host tables the mod uses at run time are filled in; the rest stay
/// uninitialized and must not be touched.
fn mock(base: usize) -> OpenVault {
    let api = Box::leak(Box::new(MaybeUninit::<HostApi>::zeroed())).as_mut_ptr();
    let host = unsafe {
        (&raw mut (*api).abi_version).write(ABI_VERSION);
        (&raw mut (*api).size).write(size_of::<HostApi>() as u32);
        (&raw mut (*api).title_base).write(base);
        (&raw mut (*api).log).write(log);
        (&raw mut (*api).memory).write(MemoryApi {
            read,
            write,
            is_readable,
            find_pattern,
            call_win64,
            title_tls_block: zero_usize,
            win32_tid: zero_u32,
        });
        (&raw mut (*api).memory_ext).write(MemoryExtApi {
            ctx: 0,
            run_guarded,
            current_script_thread: script_thread,
            register_script_observer: observe,
            unregister_script_observer: unobserve,
            patch_live,
            output_size,
        });
        Host::from_raw(api).expect("mock host")
    };
    OpenVault { host, dead: AtomicBool::new(false), state: Mutex::new(State::new(Config::default())) }
}

fn put(buf: &mut [u8], off: usize, v: &[u8]) {
    buf[off..off + v.len()].copy_from_slice(v);
}

static CALLS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static COMP: AtomicUsize = AtomicUsize::new(0);
static INFO: AtomicUsize = AtomicUsize::new(0);

fn called(s: String) {
    CALLS.lock().unwrap().push(s);
}
extern "win64" fn t_comp(id: u32) -> usize {
    called(format!("comp {id:#x}"));
    COMP.load(Ordering::SeqCst)
}
unsafe extern "win64" fn t_flag(_lock: usize, layer: u32, vals: *const u32, force: u32) {
    called(format!("flag {layer} {:?} {force}", unsafe { std::slice::from_raw_parts(vals, 3) }));
}
extern "win64" fn t_swing(_comp: usize, r: f32, a: u32, b: u32) {
    called(format!("swing {r} {a} {b}"));
}
extern "win64" fn t_ratio_set(_lock: usize, r: f32, a: u32, b: u32) {
    called(format!("setratio {r} {a} {b}"));
}
extern "win64" fn t_ratio_get(_comp: usize) -> f32 {
    0.0
}
extern "win64" fn t_info(id: u32) -> usize {
    called(format!("info {id}"));
    INFO.load(Ordering::SeqCst)
}

#[test]
fn scan_and_unlock() {
    let mut image = vec![0u8; IMAGE_LEN];
    let base = image.as_ptr() as usize;
    let (count, elem, idx) = (0x100usize, 0x200usize, 5usize);
    let mut data = vec![0u8; count * elem];
    let mut flags = vec![0u32; count];
    let mut pool = vec![0u8; 0x40];
    let mut ped = vec![0u8; 0x100];
    let mut model = vec![0u8; 0x100];
    let mut info = vec![0u8; 0x100];
    let mut comp = vec![0u8; 0x200];
    let lock = vec![0u8; 0x200];

    put(&mut ped, ENT_POS, &(-606.5_f32).to_le_bytes());
    put(&mut ped, ENT_POS + 4, &(-292.1_f32).to_le_bytes());
    put(&mut ped, ENT_POS + 8, &3.46_f32.to_le_bytes());
    put(&mut model, MODEL_ID, &7u32.to_le_bytes());
    put(&mut info, MODEL_INFO_HASH, &VAULT.to_le_bytes());
    put(&mut comp, COMP_LOCK, &(lock.as_ptr() as usize).to_le_bytes());
    comp[COMP_TYPE] = COMP_TYPE_HINGED;
    COMP.store(comp.as_ptr() as usize, Ordering::SeqCst);
    INFO.store(info.as_ptr() as usize, Ordering::SeqCst);

    flags[idx] = 0x8000_0000;
    let door = &mut data[idx * elem..][..elem];
    put(door, 0, &0x7FF0_0000_1000_usize.to_le_bytes());
    put(door, ENT_MODEL_PTR, &(model.as_ptr() as usize).to_le_bytes());
    put(door, ENT_ID, &0x80042u32.to_le_bytes());
    put(door, ENT_POS, &(-606.14_f32 - 64.0).to_le_bytes());
    put(door, ENT_POS + 4, &(-292.40_f32).to_le_bytes());
    put(door, ENT_POS + 8, &2.44_f32.to_le_bytes());
    put(door, ENT_POS + 12, &2i16.to_le_bytes());

    put(&mut pool, POOL_DATA, &(data.as_ptr() as usize).to_le_bytes());
    put(&mut pool, POOL_ELEM, &(elem as u32).to_le_bytes());
    put(&mut pool, POOL_COUNT, &(count as u32).to_le_bytes());
    put(&mut pool, POOL_FLAGS, &(flags.as_ptr() as usize).to_le_bytes());
    put(&mut pool, POOL_MASK, &0x8000_0000_u32.to_le_bytes());
    put(&mut image, RVA_G_OBJECT_POOL, &(pool.as_ptr() as usize).to_le_bytes());
    put(&mut image, RVA_G_LOCAL_PLAYER, &(ped.as_ptr() as usize).to_le_bytes());

    let fns = FnAddrs {
        get_door_comp: t_comp as *const () as usize,
        set_flag_layer: t_flag as *const () as usize,
        swing_away: t_swing as *const () as usize,
        set_open_ratio: t_ratio_set as *const () as usize,
        get_open_ratio: t_ratio_get as *const () as usize,
        get_model_info: t_info as *const () as usize,
    };
    let m = mock(base);
    m.run_doors(&mut m.state(), &fns, base);

    let mut want = vec!["info 7".to_owned(), "comp 0x80042".to_owned()];
    want.extend((0..=10).map(|layer| format!("flag {layer} [0, 0, 1] 0")));
    want.extend(["flag 11 [1, 0, 0] 0", "swing 1 1 7", "setratio 1 0 7"].map(str::to_owned));
    assert_eq!(*CALLS.lock().unwrap(), want);
}

#[test]
fn site_flags_set_and_released() {
    let mut image = vec![0u8; IMAGE_LEN];
    let sites: Vec<Vec<AtomicU8>> =
        (0..3).map(|_| (0..0x500).map(|_| AtomicU8::new(0)).collect()).collect();
    let flags = || sites.iter().map(|s| s[SITE_FLAGS_HI].load(Ordering::Relaxed)).collect::<Vec<_>>();
    sites[1][SITE_FLAGS_HI].store(0x01, Ordering::Relaxed);
    sites[2][SITE_FLAGS_HI].store(SITE_BIT_NO_ALARM, Ordering::Relaxed);
    put(&mut image, RVA_SITE_COUNT, &3u32.to_le_bytes());
    for (i, s) in sites.iter().enumerate() {
        put(&mut image, RVA_SITE_PTRS + i * 8, &(s.as_ptr() as usize).to_le_bytes());
    }
    let base = image.as_ptr() as usize;
    let m = mock(base);
    let mut st = m.state();

    m.run_sites(&mut st, base);
    assert_eq!(flags(), [0x04, 0x05, 0x04]);
    st.cfg.no_police_timer = true;
    m.run_sites(&mut st, base);
    assert_eq!(flags(), [0x14, 0x15, 0x14]);
    // Turning one setting off gives back only its bit, and never one the title had set.
    st.cfg.no_police_timer = false;
    m.run_sites(&mut st, base);
    assert_eq!(flags(), [0x04, 0x05, 0x04]);
    st.cfg.block_alarm = false;
    m.run_sites(&mut st, base);
    assert_eq!(flags(), [0x00, 0x01, 0x04]);
    assert!(st.site_marks.is_empty());
}

#[test]
fn alarm_start_blocked_and_restored() {
    let mut code = ALARM_START_PROLOGUE.to_vec();
    let base = (code.as_mut_ptr() as usize).wrapping_sub(RVA_ALARM_START);
    let at = |i: usize| unsafe { ((base + RVA_ALARM_START + i) as *const u8).read_volatile() };
    let m = mock(base);
    let mut st = m.state();

    m.patch_alarm_start(&mut st, base);
    assert!(st.alarm_start_patched);
    assert_eq!((at(0), at(1)), (0xC3, ALARM_START_PROLOGUE[1]));
    m.unpatch_alarm_start(&mut st, base);
    assert!(!st.alarm_start_patched);
    assert_eq!(at(0), ALARM_START_PROLOGUE[0]);

    // Unknown code is left alone, and not tried again.
    unsafe { ((base + RVA_ALARM_START + 5) as *mut u8).write_volatile(0) };
    m.patch_alarm_start(&mut st, base);
    assert!(!st.alarm_start_patched && !st.cfg.block_alarm_start);
    assert_eq!(at(0), ALARM_START_PROLOGUE[0]);
    drop(code);
}

/// `Phase::Ready` with the mod switched off: a tick must undo the patch.
#[test]
fn switching_off_undoes_changes() {
    let mut code = ALARM_START_PROLOGUE.to_vec();
    // The site list is empty: its count reads as zero from this image.
    let mut image = vec![0u8; IMAGE_LEN];
    put(&mut image, RVA_ALARM_START, &code);
    code.clear();
    let base = image.as_mut_ptr() as usize;
    let first = || unsafe { ((base + RVA_ALARM_START) as *const u8).read_volatile() };
    let fns = FnAddrs {
        get_door_comp: 0,
        set_flag_layer: 0,
        swing_away: 0,
        set_open_ratio: 0,
        get_open_ratio: 0,
        get_model_info: 0,
    };
    let m = mock(base);
    {
        let mut st = m.state();
        st.phase = Phase::Ready(fns, base);
        m.patch_alarm_start(&mut st, base);
        st.cfg.enabled = false;
    }
    assert_eq!(first(), 0xC3);
    m.tick(0, 0.016, true);
    assert_eq!(first(), ALARM_START_PROLOGUE[0]);
    drop(image);
}

#[test]
fn shipped_ini_is_understood() {
    let cfg = parse_ini(DEFAULT_INI, |msg| panic!("{msg}"));
    let d = Config::default();
    assert_eq!(cfg.models, d.models);
    assert_eq!((cfg.enabled, cfg.radius, cfg.interval), (d.enabled, d.radius, d.interval));
    assert_eq!((cfg.block_alarm, cfg.block_alarm_start), (d.block_alarm, d.block_alarm_start));
    assert_eq!((cfg.no_police_timer, cfg.diag, cfg.probe), (d.no_police_timer, d.diag, d.probe));

    let cfg = parse_ini("\u{feff}[x]\nmodels = 0x1, 88F8E77793317CE0\nradius = 999 ; far\n", |_| {});
    assert_eq!(cfg.models, [KNOWN_VAULT_MODELS, &[1]].concat());
    assert_eq!(cfg.radius, 200.0);
}

#[test]
fn hash_parse() {
    assert_eq!(parse_hash("0x88F8E77793317CE0"), Some(VAULT));
    assert_eq!(parse_hash("zz"), None);
}
