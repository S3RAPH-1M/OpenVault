mod sigs;

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::{offset_of, size_of, zeroed};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::Mutex;

const EXPECT_IMAGE_SIZE: u32 = 184_995_840;
const EXPECT_TIMESTAMP: u32 = 0x6AF7_83D4;

const RVA_GET_DOOR_COMP: usize = 0x04FB_BE70;
const RVA_SET_FLAG_LAYER: usize = 0x0136_0120;
const RVA_SET_OPEN_RATIO: usize = 0x005E_8200;
const RVA_SWING_AWAY: usize = 0x03AE_8940;
const RVA_GET_OPEN_RATIO: usize = 0x03AE_9520;
const RVA_GET_MODEL_INFO: usize = 0x04E9_29D0;
const RVA_G_OBJECT_POOL: usize = 0x0ABB_E2E8;
const RVA_G_LOCAL_PLAYER: usize = 0x0AB5_6E38;

const ENT_MODEL_PTR: usize = 0x20;
const ENT_ID: usize = 0x9C;
const ENT_POS: usize = 0x70;
const MODEL_ID: usize = 0x5C;
const MODEL_INFO_HASH: usize = 0x60;
const COMP_LOCK: usize = 0x40;
const COMP_TYPE: usize = 0x7E;
const COMP_TYPE_HINGED: u8 = 3;
const POOL_DATA: usize = 0x00;
const POOL_ELEM: usize = 0x08;
const POOL_COUNT: usize = 0x0C;
const POOL_FLAGS: usize = 0x28;
const POOL_MASK: usize = 0x30;

const RVA_GATE_LOADING: usize = 0x0745_3ED0;
const RVA_GATE_INIT_DONE: usize = 0x092E_0460;
const RVA_GATE_A: usize = 0x0744_6278;
const RVA_GATE_B: usize = 0x0ABB_E2E0;
const RVA_GATE_C: usize = 0x0ABB_E2E1;

const RVA_SITE_PTRS: usize = 0x0AB7_67F0;
const RVA_SITE_COUNT: usize = 0x0AB7_6970;
const MAX_SITES: usize = 48;
const SITE_FLAGS_HI: usize = 0x215;
const SITE_BIT_NO_ALARM: u8 = 0x04;
const SITE_BIT_NO_POLICE: u8 = 0x10;

const RVA_ALARM_START: usize = 0x02DD_BC90;
const ALARM_START_PROLOGUE: [u8; 14] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec];

const KNOWN_VAULT_MODELS: &[u64] = &[0x88F8_E777_9331_7CE0, 0xEE93_20A6_59DC_5F42];

const LAYER_UNLOCK: [u32; 3] = [0, 0, 1];
const LAYER_OVERRIDE: [u32; 3] = [1, 0, 0];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct StrView {
    data: *const u8,
    len: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Handle {
    id: u32,
    generation: u32,
}

#[repr(C)]
pub struct TargetImage {
    size: u32,
    coff_timestamp: u32,
    base_address: u64,
    image_size: u64,
    build: StrView,
}

type TickFn = unsafe extern "C" fn(*mut c_void, f64);

#[repr(C)]
pub struct HostApi {
    size: u32,
    abi_major: u16,
    abi_minor: u16,
    ctx: *mut c_void,
    log: Option<unsafe extern "C" fn(*mut c_void, i32, StrView)>,
    register_tick: Option<unsafe extern "C" fn(*mut c_void, TickFn, *mut c_void, *mut Handle) -> i32>,
    unregister_tick: Option<unsafe extern "C" fn(*mut c_void, Handle) -> i32>,
    query_capability: *const c_void,
    register_ui: *const c_void,
    unregister_ui: *const c_void,
    invoke_native: *const c_void,
    invoke_interface: *const c_void,
    resolve_native_name: *const c_void,
    is_menu_open: *const c_void,
    target_image: Option<unsafe extern "C" fn(*mut c_void, *mut TargetImage) -> i32>,
}

#[repr(C)]
pub struct PluginInfo {
    size: u32,
    abi_major: u16,
    abi_minor: u16,
    name: StrView,
    version: StrView,
    author: StrView,
}

#[repr(C)]
struct Mbi {
    base: usize,
    alloc_base: usize,
    alloc_protect: u32,
    partition: u16,
    pad: u16,
    region_size: usize,
    state: u32,
    protect: u32,
    kind: u32,
}

#[link(name = "kernel32")]
extern "system" {
    fn VirtualQuery(addr: *const c_void, buf: *mut Mbi, len: usize) -> usize;
    fn GetModuleHandleExW(flags: u32, name: *const c_void, out: *mut isize) -> i32;
    fn GetModuleFileNameW(module: isize, buf: *mut u16, size: u32) -> u32;
    fn ReadProcessMemory(process: isize, addr: *const c_void, buf: *mut c_void, size: usize, read: *mut usize) -> i32;
    fn GetCurrentProcess() -> isize;
    fn GetCurrentThreadId() -> u32;
    fn VirtualProtect(addr: *mut c_void, size: usize, new: u32, old: *mut u32) -> i32;
    fn FlushInstructionCache(process: isize, addr: *const c_void, size: usize) -> i32;
}

type GetDoorComp = unsafe extern "system" fn(u32) -> usize;
type SetFlagLayer = unsafe extern "system" fn(usize, u32, *const u32, u32);
type SwingAway = unsafe extern "system" fn(usize, f32, u32, u32);
type SetOpenRatio = unsafe extern "system" fn(usize, f32, u32, u32);
type GetOpenRatio = unsafe extern "system" fn(usize) -> f32;
type GetModelInfo = unsafe extern "system" fn(u32) -> usize;

struct Fns {
    get_door_comp: GetDoorComp,
    set_flag_layer: SetFlagLayer,
    swing_away: SwingAway,
    set_open_ratio: SetOpenRatio,
    get_open_ratio: GetOpenRatio,
    get_model_info: GetModelInfo,
}

struct Config {
    enabled: bool,
    models: Vec<u64>,
    radius: f32,
    interval: f64,
    open_threshold: f32,
    require_hinged: bool,
    max_doors: usize,
    probe: bool,
    start_delay: f64,
    full_open: f32,
    retry_secs: f64,
    force_flag: u32,
    block_alarm: bool,
    no_police_timer: bool,
    site_interval: f64,
    diag: bool,
    block_alarm_start: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            models: KNOWN_VAULT_MODELS.to_vec(),
            radius: 10.0,
            interval: 1.0,
            open_threshold: 0.7,
            require_hinged: true,
            max_doors: 8,
            probe: false,
            start_delay: 5.0,
            full_open: 0.97,
            retry_secs: 3.0,
            force_flag: 0,
            block_alarm: true,
            no_police_timer: false,
            site_interval: 0.25,
            diag: false,
            block_alarm_start: true,
        }
    }
}

enum Phase {
    Unverified,
    Ready(Fns, usize),
    Failed,
}

struct State {
    cfg: Config,
    phase: Phase,
    acc: f64,
    clock: f64,
    once: HashMap<(usize, u8), f64>,
    probed: Vec<u64>,
    stats_logged: bool,
    cursor: usize,
    flags_buf: Vec<u8>,
    chunk_buf: Vec<u8>,
    slow_count: u32,
    attempts: HashMap<usize, u32>,
    gate_since: Option<std::time::Instant>,
    gate_announced: bool,
    last_gate_log: std::time::Instant,
    acc_sites: f64,
    site_marks: HashMap<usize, u8>,
    sites_logged: usize,
    snaps: HashMap<usize, Vec<u8>>,
    diag_lines: usize,
    start_patch: Option<usize>,
    blocked_seen: u32,
}

static HOST: AtomicPtr<HostApi> = AtomicPtr::new(ptr::null_mut());
static TICK_HANDLE: Mutex<Option<Handle>> = Mutex::new(None);
static STATE: Mutex<Option<State>> = Mutex::new(None);
static DEAD: AtomicBool = AtomicBool::new(false);

const NAME: &str = "vault-open";
const VERSION: &str = "0.2.0";
const AUTHOR: &str = "local";

fn sv(s: &'static str) -> StrView {
    StrView { data: s.as_ptr(), len: s.len() }
}

fn log(level: i32, msg: &str) {
    unsafe {
        let h = HOST.load(Ordering::Acquire);
        if h.is_null() {
            return;
        }
        let host = &*h;
        if (host.size as usize) < offset_of!(HostApi, log) + size_of::<usize>() {
            return;
        }
        if let Some(f) = host.log {
            let full = format!("[vault-open] {}", msg);
            f(host.ctx, level, StrView { data: full.as_ptr(), len: full.len() });
        }
    }
}

fn info(msg: &str) {
    log(2, msg)
}
fn warn(msg: &str) {
    log(3, msg)
}
fn error(msg: &str) {
    log(4, msg)
}

unsafe fn read_into(addr: usize, buf: &mut [u8]) -> bool {
    if addr < 0x10000 || buf.is_empty() {
        return false;
    }
    let mut got = 0usize;
    let ok = ReadProcessMemory(GetCurrentProcess(), addr as *const c_void, buf.as_mut_ptr() as *mut c_void, buf.len(), &mut got);
    ok != 0 && got == buf.len()
}

fn readable(addr: usize, len: usize) -> bool {
    if len == 0 {
        return true;
    }
    let end = match addr.checked_add(len) {
        Some(e) => e,
        None => return false,
    };
    let mut b = [0u8; 1];
    unsafe { read_into(addr, &mut b) && read_into(end - 1, &mut b) }
}

unsafe fn rd<T: Copy>(addr: usize) -> Option<T> {
    let mut v = std::mem::MaybeUninit::<T>::uninit();
    let sl = std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, size_of::<T>());
    if read_into(addr, sl) {
        Some(v.assume_init())
    } else {
        None
    }
}

fn decode_pos_bytes(a: &[u8]) -> Option<[f32; 3]> {
    if a.len() < 16 {
        return None;
    }
    let f = |o: usize| f32::from_le_bytes([a[o], a[o + 1], a[o + 2], a[o + 3]]);
    let lo = i16::from_le_bytes([a[12], a[13]]) as f32;
    let hi = i16::from_le_bytes([a[14], a[15]]) as f32;
    let p = [f(0) + lo * 32.0, f(4) + hi * 32.0, f(8)];
    if p.iter().all(|v| v.is_finite() && v.abs() < 1.0e6) {
        Some(p)
    } else {
        None
    }
}

unsafe fn decode_pos(e: usize) -> Option<[f32; 3]> {
    let a: [u8; 16] = rd(e + ENT_POS)?;
    decode_pos_bytes(&a)
}

fn parse_hash(s: &str) -> Option<u64> {
    let t = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    if t.is_empty() || t.len() > 16 {
        return None;
    }
    u64::from_str_radix(t, 16).ok()
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn module_dir() -> Option<PathBuf> {
    unsafe {
        let mut h: isize = 0;
        let ok = GetModuleHandleExW(0x4 | 0x2, module_dir as *const c_void, &mut h);
        if ok == 0 {
            return None;
        }
        let mut buf = [0u16; 1024];
        let n = GetModuleFileNameW(h, buf.as_mut_ptr(), buf.len() as u32) as usize;
        if n == 0 || n >= buf.len() {
            return None;
        }
        let s = String::from_utf16_lossy(&buf[..n]);
        PathBuf::from(s).parent().map(|p| p.to_path_buf())
    }
}

fn load_config() -> Config {
    let mut cfg = Config::default();
    let mut candidates = Vec::new();
    if let Some(d) = module_dir() {
        candidates.push(d.join("vault-open.ini"));
        if let Some(p) = d.parent() {
            candidates.push(p.join("vault-open.ini"));
        }
    }
    let mut text = None;
    for c in &candidates {
        if let Ok(md) = std::fs::metadata(c) {
            if md.len() <= 64 * 1024 {
                if let Ok(t) = std::fs::read_to_string(c) {
                    info(&format!("config: {}", c.display()));
                    text = Some(t);
                    break;
                }
            }
        }
    }
    let text = match text {
        Some(t) => t,
        None => {
            warn("vault-open.ini not found beside the plugin; using defaults");
            return cfg;
        }
    };
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let (k, v) = match line.split_once('=') {
            Some(kv) => kv,
            None => continue,
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.split(';').next().unwrap_or("").trim();
        match k.as_str() {
            "enabled" => {
                if let Some(b) = parse_bool(v) {
                    cfg.enabled = b
                }
            }
            "models" => {
                let mut list = Vec::new();
                for tok in v.split(|c: char| c == ',' || c.is_whitespace()) {
                    if tok.is_empty() {
                        continue;
                    }
                    match parse_hash(tok) {
                        Some(h) if h != 0 => list.push(h),
                        _ => warn(&format!("ignoring bad model hash '{}'", tok)),
                    }
                }
                for h in list {
                    if !cfg.models.contains(&h) {
                        cfg.models.push(h);
                    }
                }
            }
            "radius" => {
                if let Ok(x) = v.parse::<f32>() {
                    if x.is_finite() {
                        cfg.radius = x.clamp(0.5, 200.0)
                    }
                }
            }
            "full_open" => {
                if let Ok(x) = v.parse::<f32>() {
                    if x.is_finite() {
                        cfg.full_open = x.clamp(0.5, 1.0)
                    }
                }
            }
            "retry_secs" => {
                if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() {
                        cfg.retry_secs = x.clamp(0.5, 120.0)
                    }
                }
            }
            "force_flag" => {
                if let Some(b) = parse_bool(v) {
                    cfg.force_flag = b as u32
                }
            }
            "start_delay_s" => {
                if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() {
                        cfg.start_delay = x.clamp(0.0, 3600.0)
                    }
                }
            }
            "interval_ms" => {
                if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() {
                        cfg.interval = x.clamp(50.0, 10000.0) / 1000.0
                    }
                }
            }
            "open_threshold" => {
                if let Ok(x) = v.parse::<f32>() {
                    if x.is_finite() {
                        cfg.open_threshold = x.clamp(0.05, 0.95)
                    }
                }
            }
            "require_hinged" => {
                if let Some(b) = parse_bool(v) {
                    cfg.require_hinged = b
                }
            }
            "max_doors" => {
                if let Ok(x) = v.parse::<usize>() {
                    cfg.max_doors = x.clamp(1, 32)
                }
            }
            "block_alarm" => {
                if let Some(b) = parse_bool(v) {
                    cfg.block_alarm = b
                }
            }
            "no_police_timer" => {
                if let Some(b) = parse_bool(v) {
                    cfg.no_police_timer = b
                }
            }
            "site_interval_ms" => {
                if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() {
                        cfg.site_interval = x.clamp(50.0, 5000.0) / 1000.0
                    }
                }
            }
            "block_alarm_start" => {
                if let Some(b) = parse_bool(v) {
                    cfg.block_alarm_start = b
                }
            }
            "diag" => {
                if let Some(b) = parse_bool(v) {
                    cfg.diag = b
                }
            }
            "probe" => {
                if let Some(b) = parse_bool(v) {
                    cfg.probe = b
                }
            }
            _ => warn(&format!("unknown ini key '{}'", k)),
        }
    }
    cfg
}

unsafe fn image_matches(base: usize) -> bool {
    if !readable(base, 0x1000) {
        return false;
    }
    let mz: u16 = ptr::read_unaligned(base as *const u16);
    if mz != 0x5A4D {
        return false;
    }
    let lfanew: u32 = ptr::read_unaligned((base + 0x3C) as *const u32);
    if lfanew < 0x40 || lfanew > 0x800 {
        return false;
    }
    let nt = base + lfanew as usize;
    let sig: u32 = ptr::read_unaligned(nt as *const u32);
    if sig != 0x0000_4550 {
        return false;
    }
    let ts: u32 = ptr::read_unaligned((nt + 8) as *const u32);
    let sz: u32 = ptr::read_unaligned((nt + 0x18 + 0x38) as *const u32);
    ts == EXPECT_TIMESTAMP && sz == EXPECT_IMAGE_SIZE
}

unsafe fn find_image_by_scan() -> Option<usize> {
    let mut cur: usize = 0x10000;
    let limit: usize = 0x7FFF_FFFE_0000;
    while cur < limit {
        let mut mbi: Mbi = zeroed();
        if VirtualQuery(cur as *const c_void, &mut mbi, size_of::<Mbi>()) == 0 {
            break;
        }
        if mbi.state == 0x1000 && mbi.base == mbi.alloc_base && mbi.region_size >= 0x1000 && image_matches(mbi.base) {
            return Some(mbi.base);
        }
        let next = mbi.base.wrapping_add(mbi.region_size);
        if next <= cur {
            break;
        }
        cur = next;
    }
    None
}

unsafe fn locate_image() -> Option<usize> {
    let h = HOST.load(Ordering::Acquire);
    if !h.is_null() {
        let host = &*h;
        if host.abi_minor >= 2 && host.size as usize >= offset_of!(HostApi, target_image) + size_of::<usize>() {
            if let Some(f) = host.target_image {
                let mut ti: TargetImage = zeroed();
                ti.size = size_of::<TargetImage>() as u32;
                let st = f(host.ctx, &mut ti);
                if st == 0 && ti.base_address != 0 {
                    return Some(ti.base_address as usize);
                }
                warn(&format!("host target_image returned status {}; scanning for the image", st));
            }
        }
    }
    find_image_by_scan()
}

unsafe fn verify_and_bind() -> Result<(Fns, usize), String> {
    let base = locate_image().ok_or_else(|| "game image not found".to_string())?;
    if !image_matches(base) {
        return Err(format!(
            "module at {:#x} is not the expected build (need SizeOfImage {} and TimeDateStamp {:#x})",
            base, EXPECT_IMAGE_SIZE, EXPECT_TIMESTAMP
        ));
    }
    for s in sigs::SIGS {
        let a = base + s.rva;
        if !readable(a, s.bytes.len()) {
            return Err(format!("{} at rva {:#x} is not readable", s.name, s.rva));
        }
        let got = std::slice::from_raw_parts(a as *const u8, s.bytes.len());
        if got != s.bytes {
            return Err(format!("{} at rva {:#x} does not match the expected bytes", s.name, s.rva));
        }
    }
    let fns = Fns {
        get_door_comp: std::mem::transmute::<usize, GetDoorComp>(base + RVA_GET_DOOR_COMP),
        set_flag_layer: std::mem::transmute::<usize, SetFlagLayer>(base + RVA_SET_FLAG_LAYER),
        swing_away: std::mem::transmute::<usize, SwingAway>(base + RVA_SWING_AWAY),
        set_open_ratio: std::mem::transmute::<usize, SetOpenRatio>(base + RVA_SET_OPEN_RATIO),
        get_open_ratio: std::mem::transmute::<usize, GetOpenRatio>(base + RVA_GET_OPEN_RATIO),
        get_model_info: std::mem::transmute::<usize, GetModelInfo>(base + RVA_GET_MODEL_INFO),
    };
    Ok((fns, base))
}

impl State {
    fn first(&mut self, e: usize, kind: u8) -> bool {
        if self.once.len() > 512 {
            self.once.clear();
        }
        if self.once.contains_key(&(e, kind)) {
            return false;
        }
        self.once.insert((e, kind), self.clock);
        true
    }

    fn rate(&mut self, e: usize, kind: u8, secs: f64) -> bool {
        if self.once.len() > 512 {
            self.once.clear();
        }
        match self.once.get(&(e, kind)) {
            Some(t) if self.clock - *t < secs => false,
            _ => {
                self.once.insert((e, kind), self.clock);
                true
            }
        }
    }
}

unsafe fn model_hash(f: &Fns, e: usize) -> Option<(u64, u64)> {
    let m: usize = rd(e + ENT_MODEL_PTR)?;
    if m < 0x10000 {
        return None;
    }
    let id: u32 = rd(m + MODEL_ID)?;
    let direct: u64 = rd(m + MODEL_INFO_HASH).unwrap_or(0);
    let info = (f.get_model_info)(id);
    if info < 0x10000 {
        return None;
    }
    let h: u64 = rd(info + MODEL_INFO_HASH)?;
    Some((h, direct))
}

unsafe fn handle_door(st: &mut State, f: &Fns, e: usize, dist: f32, model: u64) {
    let id: u32 = match rd(e + ENT_ID) {
        Some(v) => v,
        None => return,
    };
    let comp = (f.get_door_comp)(id);
    if comp < 0x10000 || !readable(comp, 0x100) {
        if st.first(e, 1) {
            warn(&format!("entity {:#x} model {:#018x} has no door component (id {:#x})", e, model, id));
        }
        return;
    }
    let lock: usize = match rd(comp + COMP_LOCK) {
        Some(v) => v,
        None => return,
    };
    if lock <= 0x10000 || !readable(lock, 0x110) {
        if st.first(e, 2) {
            warn(&format!("door component {:#x} has no usable lock object ({:#x})", comp, lock));
        }
        return;
    }
    let ty: u8 = match rd(comp + COMP_TYPE) {
        Some(v) => v,
        None => return,
    };
    if st.cfg.require_hinged && ty != COMP_TYPE_HINGED {
        if st.first(e, 3) {
            warn(&format!(
                "door entity {:#x} model {:#018x} has component type {} (not hinged); skipped, set require_hinged = 0 to force",
                e, model, ty
            ));
        }
        return;
    }
    if st.first(e, 4) {
        info(&format!(
            "door found: entity {:#x} model {:#018x} comp {:#x} lock {:#x} type {} dist {:.2}",
            e, model, comp, lock, ty, dist
        ));
    }
    let ratio = (f.get_open_ratio)(comp);
    let mag = if ratio.is_finite() { ratio.abs() } else { 0.0 };
    if mag >= st.cfg.full_open {
        st.attempts.remove(&e);
        if st.rate(e, 6, 120.0) {
            info(&format!("door entity {:#x} is fully open (ratio {:.3}); leaving it alone", e, ratio));
        }
        return;
    }
    let tries = *st.attempts.get(&e).unwrap_or(&0);
    let wait = if tries >= 6 { 30.0 } else { st.cfg.retry_secs };
    if !st.rate(e, 7, wait) {
        return;
    }
    st.attempts.insert(e, tries + 1);
    for layer in 0..=10u32 {
        (f.set_flag_layer)(lock, layer, LAYER_UNLOCK.as_ptr(), 0);
    }
    (f.set_flag_layer)(lock, 11, LAYER_OVERRIDE.as_ptr(), 0);
    if mag < 0.05 {
        (f.swing_away)(comp, 1.0, 1, 7);
        (f.set_open_ratio)(lock, 1.0, st.cfg.force_flag, 7);
    } else {
        let target = if ratio < 0.0 { -1.0 } else { 1.0 };
        (f.set_open_ratio)(lock, target, st.cfg.force_flag, 7);
    }
    info(&format!(
        "door entity {:#x}: ratio {:.3} -> opening (attempt {}, force_flag {})",
        e,
        ratio,
        tries + 1,
        st.cfg.force_flag
    ));
}

unsafe fn gate_values(base: usize) -> Option<(u32, u8, u8, u8, u8)> {
    let loading: u32 = rd(base + RVA_GATE_LOADING)?;
    let init: u8 = rd(base + RVA_GATE_INIT_DONE)?;
    let a: u8 = rd(base + RVA_GATE_A)?;
    let b: u8 = rd(base + RVA_GATE_B)?;
    let c: u8 = rd(base + RVA_GATE_C)?;
    Some((loading, init, a, b, c))
}

unsafe fn gate_open(base: usize) -> bool {
    match gate_values(base) {
        Some((loading, init, a, b, c)) => loading == 0 && init == 1 && a == 0 && b == 0 && c == 0,
        None => false,
    }
}

unsafe fn run(st: &mut State, f: &Fns, base: usize) {
    let ped: usize = match rd(base + RVA_G_LOCAL_PLAYER) {
        Some(v) if v > 0x10000 => v,
        _ => return,
    };
    let pp = match decode_pos(ped) {
        Some(p) => p,
        None => return,
    };
    let pool: usize = match rd(base + RVA_G_OBJECT_POOL) {
        Some(v) if v > 0x10000 => v,
        _ => return,
    };
    let data: usize = rd(pool + POOL_DATA).unwrap_or(0);
    let elem: u32 = rd(pool + POOL_ELEM).unwrap_or(0);
    let count: u32 = rd(pool + POOL_COUNT).unwrap_or(0);
    let flags: usize = rd(pool + POOL_FLAGS).unwrap_or(0);
    let mask: u32 = rd(pool + POOL_MASK).unwrap_or(0);
    if data < 0x10000 || flags < 0x10000 || !(0xA0..=0x4000).contains(&elem) || !(0x40..=0x8000).contains(&count) {
        if !st.stats_logged {
            warn(&format!(
                "object pool looks invalid (data {:#x} elem {:#x} count {:#x} flags {:#x})",
                data, elem, count, flags
            ));
            st.stats_logged = true;
        }
        return;
    }
    let (elem, count) = (elem as usize, count as usize);
    if st.cursor == 0 || st.flags_buf.len() != count * 4 {
        st.cursor = 0;
        st.flags_buf.resize(count * 4, 0);
        if !read_into(flags, &mut st.flags_buf[..]) {
            return;
        }
    }
    if !st.stats_logged {
        info(&format!(
            "object pool: data {:#x} elem {:#x} count {} flags {:#x} mask {:#x}",
            data, elem, count, flags, mask
        ));
        st.stats_logged = true;
    }
    const CHUNK: usize = 256;
    let r2 = st.cfg.radius * st.cfg.radius;
    let mut handled = 0usize;
    let started = std::time::Instant::now();
    let mut buf = std::mem::take(&mut st.chunk_buf);
    buf.resize(CHUNK * elem, 0);
    let mut i0 = if st.cursor < count { st.cursor } else { 0 };
    st.cursor = 0;
    'sweep: while i0 < count {
        if started.elapsed().as_micros() > 3000 {
            st.cursor = i0;
            break;
        }
        let n = CHUNK.min(count - i0);
        let live = |st: &State, i: usize| -> bool {
            let o = i * 4;
            let fl = u32::from_le_bytes([st.flags_buf[o], st.flags_buf[o + 1], st.flags_buf[o + 2], st.flags_buf[o + 3]]);
            (!fl & mask) == 0
        };
        let any = (i0..i0 + n).any(|i| live(st, i));
        if any && read_into(data + i0 * elem, &mut buf[..n * elem]) {
            for j in 0..n {
                let i = i0 + j;
                if !live(st, i) {
                    continue;
                }
                let eb = &buf[j * elem..(j + 1) * elem];
                let vt = u64::from_le_bytes([eb[0], eb[1], eb[2], eb[3], eb[4], eb[5], eb[6], eb[7]]);
                if vt <= 0x10000 {
                    continue;
                }
                let p = match decode_pos_bytes(&eb[ENT_POS..ENT_POS + 16]) {
                    Some(p) => p,
                    None => continue,
                };
                let d2 = (p[0] - pp[0]).powi(2) + (p[1] - pp[1]).powi(2) + (p[2] - pp[2]).powi(2);
                if !(d2 <= r2) {
                    continue;
                }
                let e = data + i * elem;
                let (model, direct) = match model_hash(f, e) {
                    Some(m) => m,
                    None => continue,
                };
                if st.cfg.probe && !st.probed.contains(&model) && st.probed.len() < 256 {
                    st.probed.push(model);
                    let id: u32 = rd(e + ENT_ID).unwrap_or(0);
                    let comp = (f.get_door_comp)(id);
                    let ty = if comp > 0x10000 { rd::<u8>(comp + COMP_TYPE).map(|v| v as i32).unwrap_or(-1) } else { -1 };
                    info(&format!(
                        "probe: model {:#018x} (direct {:#018x}) entity {:#x} dist {:.2} door_comp {:#x} type {}",
                        model,
                        direct,
                        e,
                        d2.sqrt(),
                        comp,
                        ty
                    ));
                }
                if !st.cfg.models.contains(&model) {
                    continue;
                }
                handle_door(st, f, e, d2.sqrt(), model);
                handled += 1;
                if handled >= st.cfg.max_doors {
                    break 'sweep;
                }
            }
        }
        i0 += n;
    }
    st.chunk_buf = buf;
}

static BLOCKED_COUNT: AtomicU32 = AtomicU32::new(0);
static BLOCKED_SITE: AtomicUsize = AtomicUsize::new(0);
static BLOCKED_PED: AtomicUsize = AtomicUsize::new(0);
static ORIG_PROLOGUE: Mutex<[u8; 14]> = Mutex::new([0; 14]);

unsafe extern "system" fn alarm_start_blocked(site: usize, ped: usize) {
    BLOCKED_SITE.store(site, Ordering::Relaxed);
    BLOCKED_PED.store(ped, Ordering::Relaxed);
    BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
}

unsafe fn write_code(addr: usize, bytes: &[u8]) -> bool {
    let mut old = 0u32;
    if VirtualProtect(addr as *mut c_void, bytes.len(), 0x40, &mut old) == 0 {
        return false;
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
    let mut tmp = 0u32;
    VirtualProtect(addr as *mut c_void, bytes.len(), old, &mut tmp);
    FlushInstructionCache(GetCurrentProcess(), addr as *const c_void, bytes.len());
    true
}

fn jump_stub(target: usize) -> [u8; 14] {
    let mut s = [0u8; 14];
    s[0] = 0xFF;
    s[1] = 0x25;
    s[6..14].copy_from_slice(&(target as u64).to_le_bytes());
    s
}

unsafe fn patch_alarm_start(st: &mut State, base: usize) {
    if st.start_patch.is_some() || !st.cfg.block_alarm_start {
        return;
    }
    let addr = base + RVA_ALARM_START;
    let mut cur = [0u8; 14];
    if !read_into(addr, &mut cur) || cur != ALARM_START_PROLOGUE {
        error("alarm start function does not match the expected bytes; not patching");
        st.cfg.block_alarm_start = false;
        return;
    }
    *ORIG_PROLOGUE.lock().unwrap() = cur;
    if write_code(addr, &jump_stub(alarm_start_blocked as usize)) {
        st.start_patch = Some(addr);
        info(&format!("alarm start function at {:#x} is now blocked", addr));
    } else {
        error("could not make the alarm start function writable; not patching");
        st.cfg.block_alarm_start = false;
    }
}

unsafe fn unpatch_alarm_start(st: &mut State) {
    if let Some(addr) = st.start_patch.take() {
        let orig = *ORIG_PROLOGUE.lock().unwrap();
        write_code(addr, &orig);
    }
}

unsafe fn report_blocked(st: &mut State) {
    let n = BLOCKED_COUNT.load(Ordering::Relaxed);
    if n != st.blocked_seen {
        st.blocked_seen = n;
        info(&format!(
            "blocked alarm start #{} t={:.2} site {:#x} ped arg {:#x}",
            n,
            st.clock,
            BLOCKED_SITE.load(Ordering::Relaxed),
            BLOCKED_PED.load(Ordering::Relaxed)
        ));
    }
}

unsafe fn site_list(base: usize) -> Vec<usize> {
    let n: u32 = match rd(base + RVA_SITE_COUNT) {
        Some(v) => v,
        None => return Vec::new(),
    };
    let n = (n as usize).min(MAX_SITES);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let p: usize = match rd(base + RVA_SITE_PTRS + i * 8) {
            Some(v) => v,
            None => break,
        };
        if p > 0x10000 && readable(p, SITE_FLAGS_HI + 1) {
            out.push(p);
        }
    }
    out
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect::<Vec<_>>().join("")
}

unsafe fn diag_sites(st: &mut State, base: usize) {
    for (idx, site) in site_list(base).into_iter().enumerate() {
        let mut snap: Vec<u8> = Vec::with_capacity(64);
        let mut b4 = [0u8; 4];
        let mut b8 = [0u8; 8];
        let mut b1 = [0u8; 1];
        read_into(site + 0x214, &mut b4);
        snap.extend_from_slice(&b4);
        read_into(site + 0x48d, &mut b1);
        snap.extend_from_slice(&b1);
        read_into(site + 0x484, &mut b8);
        snap.extend_from_slice(&b8);
        let mut b8b = [0u8; 8];
        read_into(site + 0x438, &mut b8b);
        snap.extend_from_slice(&b8b);
        let mut b8c = [0u8; 8];
        read_into(site + 0x168, &mut b8c);
        let tm = usize::from_le_bytes(b8c);
        let mut tb = [0u8; 0x30];
        if tm > 0x10000 {
            read_into(tm, &mut tb);
        }
        snap.extend_from_slice(&tb);
        if st.snaps.get(&site) == Some(&snap) {
            continue;
        }
        if st.diag_lines >= 400 {
            return;
        }
        st.diag_lines += 1;
        let first = !st.snaps.contains_key(&site);
        st.snaps.insert(site, snap.clone());
        info(&format!(
            "diag t={:.2} site#{} {:#x}{} flags214={} fired48d={} pend484={} incident438={} timer168={}",
            st.clock,
            idx,
            site,
            if first { " (first)" } else { "" },
            hex(&snap[0..4]),
            hex(&snap[4..5]),
            hex(&snap[5..13]),
            hex(&snap[13..21]),
            hex(&snap[21..])
        ));
    }
    if st.snaps.len() > 256 {
        st.snaps.clear();
    }
}

unsafe fn run_sites(st: &mut State, base: usize) {
    if st.cfg.diag {
        diag_sites(st, base);
    }
    let mut want = 0u8;
    if st.cfg.block_alarm {
        want |= SITE_BIT_NO_ALARM;
    }
    if st.cfg.no_police_timer {
        want |= SITE_BIT_NO_POLICE;
    }
    if want == 0 {
        return;
    }
    if st.site_marks.len() > 256 {
        st.site_marks.clear();
    }
    for site in site_list(base) {
        let cell = &*((site + SITE_FLAGS_HI) as *const AtomicU8);
        let cur = cell.load(Ordering::Relaxed);
        let missing = want & !cur;
        if missing == 0 {
            continue;
        }
        cell.fetch_or(missing, Ordering::Relaxed);
        *st.site_marks.entry(site).or_insert(0) |= missing;
        if st.sites_logged < 64 {
            st.sites_logged += 1;
            info(&format!(
                "robbery site {:#x}: flags byte {:#04x} -> {:#04x} (alarm zone trigger blocked: {}, police timer blocked: {})",
                site,
                cur,
                cur | missing,
                want & SITE_BIT_NO_ALARM != 0,
                want & SITE_BIT_NO_POLICE != 0
            ));
        }
    }
}

unsafe fn restore_sites(st: &mut State, base: usize) {
    let live = site_list(base);
    for (site, bits) in st.site_marks.drain() {
        if live.contains(&site) {
            let cell = &*((site + SITE_FLAGS_HI) as *const AtomicU8);
            cell.fetch_and(!bits, Ordering::Relaxed);
        }
    }
}

unsafe extern "C" fn on_tick(_user: *mut c_void, dt: f64) {
    if DEAD.load(Ordering::Relaxed) {
        return;
    }
    let r = catch_unwind(AssertUnwindSafe(|| {
        let mut guard = match STATE.try_lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let st = match guard.as_mut() {
            Some(s) => s,
            None => return,
        };
        let dt = if dt.is_finite() && dt > 0.0 { dt.min(1.0) } else { 0.0 };
        st.clock += dt;
        st.acc += dt;
        st.acc_sites += dt;
        let doors_due = st.acc >= st.cfg.interval;
        let sites_due = st.acc_sites >= st.cfg.site_interval;
        if !doors_due && !sites_due {
            return;
        }
        if doors_due {
            st.acc = 0.0;
        }
        if sites_due {
            st.acc_sites = 0.0;
        }
        if dt > 0.25 {
            return;
        }
        if matches!(st.phase, Phase::Unverified) {
            match verify_and_bind() {
                Ok((fns, base)) => {
                    info(&format!("verified game build; image base {:#x}; ready", base));
                    st.phase = Phase::Ready(fns, base);
                }
                Err(e) => {
                    error(&format!("{}; plugin stays inactive", e));
                    st.phase = Phase::Failed;
                    return;
                }
            }
        }
        let (fns, base) = match &st.phase {
            Phase::Ready(f, b) => (Fns { ..*f }, *b),
            _ => return,
        };
        if !gate_open(base) {
            st.gate_since = None;
            if st.last_gate_log.elapsed().as_secs() >= 30 {
                st.last_gate_log = std::time::Instant::now();
                info(&format!("waiting for the world to finish loading (gate values {:?})", gate_values(base)));
            }
            return;
        }
        let since = *st.gate_since.get_or_insert_with(std::time::Instant::now);
        if since.elapsed().as_secs_f64() < st.cfg.start_delay {
            return;
        }
        if !st.gate_announced {
            st.gate_announced = true;
            info(&format!(
                "world ready (gate values {:?}); tick thread id {}",
                gate_values(base),
                GetCurrentThreadId()
            ));
        }
        if sites_due {
            patch_alarm_start(st, base);
            report_blocked(st);
            run_sites(st, base);
        }
        if !doors_due {
            return;
        }
        let t0 = std::time::Instant::now();
        run(st, &fns, base);
        let ms = t0.elapsed().as_millis();
        if ms > 15 {
            st.slow_count += 1;
            warn(&format!("scan took {} ms ({} slow so far)", ms, st.slow_count));
            if st.slow_count >= 3 {
                DEAD.store(true, Ordering::Relaxed);
                error("scan is too slow; plugin disabled for this session");
            }
        }
    }));
    if r.is_err() {
        DEAD.store(true, Ordering::Relaxed);
        error("internal panic; plugin disabled for this session");
    }
}

impl Clone for Fns {
    fn clone(&self) -> Self {
        *self
    }
}
impl Copy for Fns {}

#[no_mangle]
pub unsafe extern "C" fn vise_plugin_init(host: *const HostApi, info_out: *mut PluginInfo) -> i32 {
    if host.is_null() || info_out.is_null() {
        return 1;
    }
    let h = &*host;
    let need = offset_of!(HostApi, register_tick) + size_of::<usize>();
    if (h.size as usize) < need || h.abi_major != 1 {
        return 2;
    }
    let out = &mut *info_out;
    out.size = size_of::<PluginInfo>() as u32;
    out.abi_major = 1;
    out.abi_minor = h.abi_minor.min(2);
    out.name = sv(NAME);
    out.version = sv(VERSION);
    out.author = sv(AUTHOR);
    HOST.store(host as *mut HostApi, Ordering::Release);
    DEAD.store(false, Ordering::Relaxed);

    let res = catch_unwind(AssertUnwindSafe(|| {
        info(&format!("loading v{} (host ABI 1.{})", VERSION, h.abi_minor));
        let cfg = load_config();
        if !cfg.enabled {
            info("disabled in ini (enabled = 0); not registering a tick");
            return false;
        }
        if cfg.models.is_empty() && !cfg.probe {
            warn("no model hashes configured and probe is off; nothing to do");
            return false;
        }
        info(&format!(
            "radius {:.1} interval {:.0} ms open_threshold {:.2} require_hinged {} models {}",
            cfg.radius,
            cfg.interval * 1000.0,
            cfg.open_threshold,
            cfg.require_hinged,
            cfg.models.iter().map(|m| format!("{:#018x}", m)).collect::<Vec<_>>().join(",")
        ));
        *STATE.lock().unwrap() = Some(State {
            cfg,
            phase: Phase::Unverified,
            acc: 0.0,
            clock: 0.0,
            once: HashMap::new(),
            probed: Vec::new(),
            stats_logged: false,
            cursor: 0,
            flags_buf: Vec::new(),
            chunk_buf: Vec::new(),
            slow_count: 0,
            attempts: HashMap::new(),
            gate_since: None,
            gate_announced: false,
            last_gate_log: std::time::Instant::now(),
            acc_sites: 0.0,
            site_marks: HashMap::new(),
            sites_logged: 0,
            snaps: HashMap::new(),
            diag_lines: 0,
            start_patch: None,
            blocked_seen: 0,
        });
        true
    }));
    match res {
        Ok(true) => {}
        Ok(false) => return 0,
        Err(_) => return 8,
    }
    let reg = match h.register_tick {
        Some(r) => r,
        None => return 3,
    };
    let mut handle = Handle { id: 0, generation: 0 };
    let st = reg(h.ctx, on_tick, ptr::null_mut(), &mut handle);
    if st != 0 {
        error(&format!("register_tick failed with status {}", st));
        return st;
    }
    *TICK_HANDLE.lock().unwrap() = Some(handle);
    info("tick registered (runs on the VISE script tick)");
    0
}

#[no_mangle]
pub unsafe extern "C" fn vise_plugin_shutdown(host: *const HostApi) {
    DEAD.store(true, Ordering::Relaxed);
    if let Ok(mut g) = STATE.lock() {
        if let Some(st) = g.as_mut() {
            if let Phase::Ready(_, base) = st.phase {
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    restore_sites(st, base);
                    unpatch_alarm_start(st);
                }));
            }
        }
    }
    if host.is_null() {
        return;
    }
    let h = &*host;
    if let Some(handle) = TICK_HANDLE.lock().unwrap().take() {
        if let Some(un) = h.unregister_tick {
            un(h.ctx, handle);
        }
    }
    info("shutdown");
    HOST.store(ptr::null_mut(), Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as M;

    static CALLS: M<Vec<String>> = M::new(Vec::new());

    unsafe extern "system" fn t_comp(id: u32) -> usize {
        CALLS.lock().unwrap().push(format!("comp {:#x}", id));
        COMP.load(Ordering::SeqCst)
    }
    unsafe extern "system" fn t_flag(lock: usize, layer: u32, a: *const u32, force: u32) {
        let v = std::slice::from_raw_parts(a, 3);
        CALLS.lock().unwrap().push(format!("flag {:#x} {} {:?} {}", lock, layer, v, force));
    }
    unsafe extern "system" fn t_swing(comp: usize, r: f32, a: u32, b: u32) {
        CALLS.lock().unwrap().push(format!("swing {:#x} {} {} {}", comp, r, a, b));
    }
    unsafe extern "system" fn t_ratio_set(lock: usize, r: f32, a: u32, b: u32) {
        CALLS.lock().unwrap().push(format!("setratio {:#x} {} {} {}", lock, r, a, b));
    }
    unsafe extern "system" fn t_ratio_get(_c: usize) -> f32 {
        0.0
    }
    unsafe extern "system" fn t_info(id: u32) -> usize {
        CALLS.lock().unwrap().push(format!("info {}", id));
        INFO.load(Ordering::SeqCst)
    }
    static COMP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static INFO: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn scan_and_unlock() {
        unsafe {
            let mut image = vec![0u8; 0x0B06_D000];
            let base = image.as_mut_ptr() as usize;
            let count = 0x100usize;
            let elem = 0x200usize;
            let mut data = vec![0u8; count * elem];
            let mut flags = vec![0u32; count];
            let mut pool = vec![0u8; 0x40];
            let mut ped = vec![0u8; 0x100];
            let mut modelobj = vec![0u8; 0x100];
            let mut infoobj = vec![0u8; 0x100];
            let mut comp = vec![0u8; 0x200];
            let mut lock = vec![0u8; 0x200];

            let w = |b: &mut Vec<u8>, off: usize, v: &[u8]| b[off..off + v.len()].copy_from_slice(v);
            w(&mut ped, ENT_POS, &(-606.5f32).to_le_bytes());
            w(&mut ped, ENT_POS + 4, &(-292.1f32).to_le_bytes());
            w(&mut ped, ENT_POS + 8, &(3.46f32).to_le_bytes());
            w(&mut pool, POOL_DATA, &(data.as_ptr() as usize).to_le_bytes());
            w(&mut pool, POOL_ELEM, &(elem as u32).to_le_bytes());
            w(&mut pool, POOL_COUNT, &(count as u32).to_le_bytes());
            w(&mut pool, POOL_FLAGS, &(flags.as_ptr() as usize).to_le_bytes());
            w(&mut pool, POOL_MASK, &(0x8000_0000u32).to_le_bytes());
            let gp = base + RVA_G_OBJECT_POOL;
            ptr::write_unaligned(gp as *mut usize, pool.as_ptr() as usize);
            ptr::write_unaligned((base + RVA_G_LOCAL_PLAYER) as *mut usize, ped.as_ptr() as usize);

            w(&mut infoobj, MODEL_INFO_HASH, &0x88F8_E777_9331_7CE0u64.to_le_bytes());
            w(&mut modelobj, MODEL_ID, &7u32.to_le_bytes());
            w(&mut modelobj, MODEL_INFO_HASH, &0x88F8_E777_9331_7CE0u64.to_le_bytes());
            let idx = 5usize;
            flags[idx] = 0x8000_0000;
            let e = data.as_mut_ptr() as usize + idx * elem;
            let eb = std::slice::from_raw_parts_mut(e as *mut u8, elem);
            eb[0..8].copy_from_slice(&0x7FF0_0000_1000usize.to_le_bytes());
            eb[ENT_MODEL_PTR..ENT_MODEL_PTR + 8].copy_from_slice(&(modelobj.as_ptr() as usize).to_le_bytes());
            eb[ENT_ID..ENT_ID + 4].copy_from_slice(&0x80042u32.to_le_bytes());
            let ex = -606.14f32 - 64.0;
            eb[ENT_POS..ENT_POS + 4].copy_from_slice(&ex.to_le_bytes());
            eb[ENT_POS + 4..ENT_POS + 8].copy_from_slice(&(-292.40f32).to_le_bytes());
            eb[ENT_POS + 8..ENT_POS + 12].copy_from_slice(&(2.44f32).to_le_bytes());
            eb[ENT_POS + 12..ENT_POS + 14].copy_from_slice(&2i16.to_le_bytes());

            w(&mut comp, COMP_LOCK, &(lock.as_ptr() as usize).to_le_bytes());
            comp[COMP_TYPE] = 3;
            COMP.store(comp.as_ptr() as usize, Ordering::SeqCst);
            INFO.store(infoobj.as_ptr() as usize, Ordering::SeqCst);

            let fns = Fns {
                get_door_comp: t_comp,
                set_flag_layer: t_flag,
                swing_away: t_swing,
                set_open_ratio: t_ratio_set,
                get_open_ratio: t_ratio_get,
                get_model_info: t_info,
            };
            let mut st = State {
                cfg: Config::default(),
                phase: Phase::Unverified,
                acc: 0.0,
                clock: 0.0,
                once: HashMap::new(),
                probed: Vec::new(),
                stats_logged: false,
                cursor: 0,
                flags_buf: Vec::new(),
                chunk_buf: Vec::new(),
                slow_count: 0,
                attempts: HashMap::new(),
                gate_since: None,
                gate_announced: false,
                last_gate_log: std::time::Instant::now(),
                acc_sites: 0.0,
                site_marks: HashMap::new(),
                sites_logged: 0,
                snaps: HashMap::new(),
                diag_lines: 0,
                start_patch: None,
                blocked_seen: 0,
            };
            run(&mut st, &fns, base);
            let calls = CALLS.lock().unwrap().clone();
            for c in &calls {
                println!("{}", c);
            }
            assert_eq!(calls.iter().filter(|c| c.starts_with("flag")).count(), 12);
            assert!(calls.iter().any(|c| c.contains("flag") && c.contains("11 [1, 0, 0] 0")));
            assert!(calls.iter().any(|c| c.contains("flag") && c.contains(" 0 [0, 0, 1] 0")));
            assert!(calls.iter().any(|c| c.starts_with("swing") && c.ends_with("1 1 7")));
            assert!(calls.iter().any(|c| c.starts_with("setratio") && c.ends_with("1 0 7")));
            assert!(calls.iter().any(|c| c == "comp 0x80042"));
            drop(image);
        }
    }

    #[test]
    fn site_flags_set_and_restore() {
        unsafe {
            let mut image = vec![0u8; 0x0B06_D000];
            let base = image.as_mut_ptr() as usize;
            let mut sites: Vec<Vec<u8>> = (0..3).map(|_| vec![0u8; 0x500]).collect();
            sites[1][SITE_FLAGS_HI] = 0x01;
            sites[2][SITE_FLAGS_HI] = SITE_BIT_NO_ALARM;
            ptr::write_unaligned((base + RVA_SITE_COUNT) as *mut u32, 3);
            for (i, s) in sites.iter().enumerate() {
                ptr::write_unaligned((base + RVA_SITE_PTRS + i * 8) as *mut usize, s.as_ptr() as usize);
            }
            let mut st = State {
                cfg: Config::default(),
                phase: Phase::Unverified,
                acc: 0.0,
                clock: 0.0,
                once: HashMap::new(),
                probed: Vec::new(),
                stats_logged: false,
                cursor: 0,
                flags_buf: Vec::new(),
                chunk_buf: Vec::new(),
                slow_count: 0,
                attempts: HashMap::new(),
                gate_since: None,
                gate_announced: false,
                last_gate_log: std::time::Instant::now(),
                acc_sites: 0.0,
                site_marks: HashMap::new(),
                sites_logged: 0,
                snaps: HashMap::new(),
                diag_lines: 0,
                start_patch: None,
                blocked_seen: 0,
            };
            run_sites(&mut st, base);
            assert_eq!(sites[0][SITE_FLAGS_HI], 0x04);
            assert_eq!(sites[1][SITE_FLAGS_HI], 0x05);
            assert_eq!(sites[2][SITE_FLAGS_HI], 0x04);
            run_sites(&mut st, base);
            assert_eq!(sites[0][SITE_FLAGS_HI], 0x04);
            restore_sites(&mut st, base);
            assert_eq!(sites[0][SITE_FLAGS_HI], 0x00);
            assert_eq!(sites[1][SITE_FLAGS_HI], 0x01);
            assert_eq!(sites[2][SITE_FLAGS_HI], 0x04);
            st.cfg.no_police_timer = true;
            run_sites(&mut st, base);
            assert_eq!(sites[0][SITE_FLAGS_HI], 0x14);
            ptr::write_unaligned((base + RVA_SITE_COUNT) as *mut u32, 9999);
            run_sites(&mut st, base);
            drop(image);
        }
    }

    #[test]
    fn code_patch_roundtrip() {
        unsafe {
            let mut buf = vec![0u8; 64];
            buf[..14].copy_from_slice(&ALARM_START_PROLOGUE);
            let a = buf.as_mut_ptr() as usize;
            let stub = jump_stub(0x1122_3344_5566_7788);
            assert_eq!(&stub[..6], &[0xFF, 0x25, 0, 0, 0, 0]);
            assert!(write_code(a, &stub));
            assert_eq!(&buf[..14], &stub);
            assert!(write_code(a, &ALARM_START_PROLOGUE));
            assert_eq!(&buf[..14], &ALARM_START_PROLOGUE);
        }
    }

    #[test]
    fn hash_parse() {
        assert_eq!(parse_hash("0x88F8E77793317CE0"), Some(0x88F8E77793317CE0));
        assert_eq!(parse_hash("zz"), None);
    }
}
