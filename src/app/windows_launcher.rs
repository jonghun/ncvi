//! Win32 Wide (`*W`, UTF-16LE) native session launcher, Common Item Dialogs,
//! Windows clipboard adapter, Error MessageBox, and `%LOCALAPPDATA%\ncvi\logs\ncvi.log` logger.

use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::sync::Mutex;

use tracing_subscriber::EnvFilter;
use windows::Win32::Foundation::{
    COLORREF, ERROR_CANCELLED, HANDLE, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreateFontIndirectW, DeleteObject, GetSysColorBrush, HDC, HFONT, HGDIOBJ,
    SetBkMode, SetTextColor, TRANSPARENT, UpdateWindow,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    FileSaveDialog, HDROP, IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CBN_EDITCHANGE,
    CBN_SELCHANGE, CBS_AUTOHSCROLL, CBS_DROPDOWN, CBS_DROPDOWNLIST, CREATESTRUCTW,
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL,
    FindWindowExW, GWLP_USERDATA, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, HCURSOR, HICON, HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW,
    IDCANCEL, IDOK, IMAGE_ICON, IsDialogMessageW, LR_DEFAULTSIZE, LoadCursorW, LoadImageW,
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MSG, MessageBoxW, NONCLIENTMETRICSW,
    RegisterClassExW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETNONCLIENTMETRICS, SW_SHOW, SendMessageW,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLORSTATIC,
    WM_DESTROY, WM_DROPFILES, WM_NCDESTROY, WM_SETFONT, WM_SETICON, WNDCLASSEXW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_ACCEPTFILES, WS_EX_CONTROLPARENT, WS_GROUP, WS_OVERLAPPED,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{PCWSTR, PWSTR, w};

use crate::descriptor::{CliOverrides, ConcatAxis, DescriptorResolver, list_available_profiles};

use super::launcher_history::{
    LauncherHistory, format_dataset_input_paths, split_dataset_input_paths,
};
use super::launcher_parser::{
    merge_launcher_overrides, parse_launcher_input_with_options,
};
use super::session::{
    BuiltSession, SessionRequest, build_session, diagnose_and_emit_toml_for_paths,
    quick_probe_dataset_summary,
};

const CF_UNICODETEXT_U32: u32 = 13;
const SS_NOPREFIX_U32: u32 = 0x0080;
const BN_CLICKED_U16: u16 = 0;

const IDC_DATASET_COMBO: i32 = 1001;
const IDC_BTN_PICK_FILES: i32 = 1002;
const IDC_BTN_PICK_ZARR: i32 = 1003;
const IDC_PREVIEW_LABEL: i32 = 1004;
const IDC_BTN_DIAG_TOML: i32 = 1005;
const IDC_PROFILE_COMBO: i32 = 1006;
const IDC_OVERLAY_EDIT: i32 = 1007;
const IDC_BTN_PICK_OVERLAY: i32 = 1008;
const IDC_CONCAT_COMBO: i32 = 1009;
const IDC_CMD_COMBO: i32 = 1010;
const IDC_PARSER_STATUS: i32 = 1011;
const IDC_ERROR_LABEL: i32 = 1012;
const IDC_BTN_DEMO_GRID: i32 = 1013;
const IDC_BTN_DEMO_POINTS: i32 = 1014;

static LOG_WRITER_LOCK: Mutex<()> = Mutex::new(());

struct FileLogWriter(PathBuf);

impl std::io::Write for FileLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _guard = LOG_WRITER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(meta) = fs::metadata(&self.0)
            && meta.len() > 1024 * 1024
        {
            let _ = fs::write(&self.0, b"");
        }
        let mut f = OpenOptions::new().create(true).append(true).open(&self.0)?;
        f.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Initialize best-effort file tracing to `%LOCALAPPDATA%\ncvi\logs\ncvi.log`.
pub fn init_windows_file_logger() {
    let Some(local_appdata) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) else {
        return;
    };
    let log_dir = PathBuf::from(local_appdata).join("ncvi").join("logs");
    if fs::create_dir_all(&log_dir).is_err() {
        return;
    }
    let log_path = log_dir.join("ncvi.log");
    let _ = tracing_subscriber::fmt()
        .with_writer(move || FileLogWriter(log_path.clone()))
        .with_ansi(false)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("ncvi=info")),
        )
        .with_target(false)
        .try_init();
}

struct ComStaGuard {
    should_uninit: bool,
}

impl ComStaGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn hwnd_from_opt(parent: Option<isize>) -> Option<HWND> {
    parent
        .filter(|&raw| raw != 0)
        .map(|raw| HWND(raw as *mut c_void))
}

pub fn show_error_box(parent_hwnd: Option<isize>, title: &str, msg: &str) {
    let t = to_wide_null(title);
    let m = to_wide_null(msg);
    unsafe {
        MessageBoxW(
            hwnd_from_opt(parent_hwnd),
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub fn show_info_box(parent_hwnd: Option<isize>, title: &str, msg: &str) {
    let t = to_wide_null(title);
    let m = to_wide_null(msg);
    unsafe {
        MessageBoxW(
            hwnd_from_opt(parent_hwnd),
            PCWSTR(m.as_ptr()),
            PCWSTR(t.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

pub fn clipboard_set_text_w(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem).cast::<u16>();
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        let _ = GlobalUnlock(hmem);

        let ok = SetClipboardData(CF_UNICODETEXT_U32, Some(HANDLE(hmem.0))).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

pub fn clipboard_get_text_w() -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| -> Option<String> {
            let handle = GetClipboardData(CF_UNICODETEXT_U32).ok()?;
            let hmem = HGLOBAL(handle.0);
            let ptr = GlobalLock(hmem).cast::<u16>();
            if ptr.is_null() {
                return None;
            }
            let mut len = 0_usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hmem);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

unsafe fn shell_item_to_path(item: &windows::Win32::UI::Shell::IShellItem) -> Option<PathBuf> {
    let raw_pwstr: PWSTR = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH).ok()? };
    if raw_pwstr.is_null() {
        return None;
    }
    let mut len = 0_usize;
    unsafe {
        while *raw_pwstr.0.add(len) != 0 {
            len += 1;
        }
    }
    let slice = unsafe { std::slice::from_raw_parts(raw_pwstr.0, len) };
    let text = String::from_utf16_lossy(slice);
    unsafe { CoTaskMemFree(Some(raw_pwstr.0.cast())) };
    Some(PathBuf::from(text))
}

fn is_cancelled_err(err: &windows::core::Error) -> bool {
    err.code() == windows::core::HRESULT::from_win32(ERROR_CANCELLED.0)
}

pub fn pick_dataset_files(parent_hwnd: Option<isize>) -> Vec<PathBuf> {
    let _com = ComStaGuard::enter();
    unsafe {
        let Ok(dialog): windows::core::Result<IFileOpenDialog> =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(
                opts | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM,
            );
        }
        let n1 = to_wide_null("NetCDF / Zarr / TOML (*.nc, *.nc4, *.toml)");
        let s1 = to_wide_null("*.nc;*.nc4;*.cdf;*.toml");
        let n2 = to_wide_null("All Files (*.*)");
        let s2 = to_wide_null("*.*");
        let specs = [
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n1.as_ptr()),
                pszSpec: PCWSTR(s1.as_ptr()),
            },
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n2.as_ptr()),
                pszSpec: PCWSTR(s2.as_ptr()),
            },
        ];
        let _ = dialog.SetFileTypes(&specs);
        let _ = dialog.SetTitle(w!("Select Dataset File(s) or TOML Descriptor"));

        if let Err(err) = dialog.Show(hwnd_from_opt(parent_hwnd)) {
            if !is_cancelled_err(&err) {
                tracing::warn!("IFileOpenDialog failed: {err}");
            }
            return Vec::new();
        }
        let Ok(results) = dialog.GetResults() else {
            return Vec::new();
        };
        let count = results.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for idx in 0..count {
            if let Ok(item) = results.GetItemAt(idx)
                && let Some(p) = shell_item_to_path(&item)
            {
                out.push(p);
            }
        }
        out
    }
}

pub fn pick_zarr_folder(parent_hwnd: Option<isize>) -> Option<PathBuf> {
    let _com = ComStaGuard::enter();
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(
                opts | FOS_PICKFOLDERS | FOS_PATHMUSTEXIST | FOS_FORCEFILESYSTEM,
            );
        }
        let _ = dialog.SetTitle(w!("Select Zarr Store Directory (.zarr)"));
        dialog.Show(hwnd_from_opt(parent_hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        shell_item_to_path(&item)
    }
}

pub fn pick_overlay_file(parent_hwnd: Option<isize>) -> Option<PathBuf> {
    let _com = ComStaGuard::enter();
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM);
        }
        let n1 = to_wide_null("TOML / CDO griddes (*.toml, *.griddes, *.txt)");
        let s1 = to_wide_null("*.toml;*.griddes;*.txt");
        let n2 = to_wide_null("All Files (*.*)");
        let s2 = to_wide_null("*.*");
        let specs = [
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n1.as_ptr()),
                pszSpec: PCWSTR(s1.as_ptr()),
            },
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n2.as_ptr()),
                pszSpec: PCWSTR(s2.as_ptr()),
            },
        ];
        let _ = dialog.SetFileTypes(&specs);
        let _ = dialog.SetTitle(w!("Select Overlay TOML or CDO griddes File"));
        dialog.Show(hwnd_from_opt(parent_hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        shell_item_to_path(&item)
    }
}

pub fn pick_save_export_path(
    parent_hwnd: Option<isize>,
    default_name: &str,
    is_toml: bool,
) -> Option<PathBuf> {
    let _com = ComStaGuard::enter();
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;
        if let Ok(opts) = dialog.GetOptions() {
            let _ = dialog.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        }
        let (n1, s1, n2, s2, ext_w, title_w) = if is_toml {
            (
                to_wide_null("TOML Descriptor (*.toml)"),
                to_wide_null("*.toml"),
                to_wide_null("All Files (*.*)"),
                to_wide_null("*.*"),
                to_wide_null("toml"),
                to_wide_null("Save Executable TOML Descriptor"),
            )
        } else {
            (
                to_wide_null("CSV Table (*.csv)"),
                to_wide_null("*.csv"),
                to_wide_null("NetCDF-4 File (*.nc)"),
                to_wide_null("*.nc"),
                to_wide_null("csv"),
                to_wide_null("Export Data as CSV or NetCDF-4"),
            )
        };
        let specs = [
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n1.as_ptr()),
                pszSpec: PCWSTR(s1.as_ptr()),
            },
            COMDLG_FILTERSPEC {
                pszName: PCWSTR(n2.as_ptr()),
                pszSpec: PCWSTR(s2.as_ptr()),
            },
        ];
        let _ = dialog.SetFileTypes(&specs);
        let _ = dialog.SetDefaultExtension(PCWSTR(ext_w.as_ptr()));
        let def_w = to_wide_null(default_name);
        let _ = dialog.SetFileName(PCWSTR(def_w.as_ptr()));
        let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

        dialog.Show(hwnd_from_opt(parent_hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        shell_item_to_path(&item)
    }
}

#[derive(Debug, Clone)]
enum LauncherChoice {
    Open {
        dataset_text: String,
        profile: Option<String>,
        overlay_text: String,
        concat_idx: usize,
        command_text: String,
    },
    DemoGrid {
        command_text: String,
    },
    DemoPoints {
        command_text: String,
    },
}

struct LauncherWindowState {
    hinstance: HINSTANCE,
    font: HFONT,
    profiles: Vec<String>,
    history: LauncherHistory,
    initial_files_text: String,
    initial_error: String,
    hwnd_dataset: HWND,
    hwnd_preview: HWND,
    hwnd_profile: HWND,
    hwnd_overlay: HWND,
    hwnd_concat: HWND,
    hwnd_cmd: HWND,
    hwnd_parser_status: HWND,
    hwnd_error: HWND,
    choice: Option<LauncherChoice>,
    closed: bool,
}

/// Show the Win32 session launcher and construct a ready-to-run `BuiltSession` (looping on open errors).
pub fn run_launcher_and_build_session(
    parent_hwnd: Option<isize>,
    initial_files: &[PathBuf],
    initial_error: Option<&str>,
    cache_slices: usize,
) -> Option<BuiltSession> {
    let mut carry_files = format_dataset_input_paths(initial_files);
    let mut carry_error = initial_error.map(ToString::to_string);

    loop {
        let choice = show_launcher_dialog(
            parent_hwnd,
            &carry_files,
            carry_error.as_deref(),
        )?;

        match choice {
            LauncherChoice::DemoGrid { command_text } => {
                let parsed = match parse_launcher_input_with_options(&command_text, false) {
                    Ok(p) => p,
                    Err(e) => {
                        carry_error = Some(e);
                        continue;
                    }
                };
                let req = SessionRequest {
                    overrides: parsed.overrides,
                    cache_slices: parsed.cache_slices.unwrap_or(cache_slices),
                    demo: !parsed.demo_points,
                    demo_points: parsed.demo_points,
                    startup_commands: parsed.commands,
                    post_open_panel: parsed.post_open_panel,
                    ..Default::default()
                };
                match build_session(&req) {
                    Ok(built) => {
                        let mut hist = LauncherHistory::load_default();
                        hist.record_command(&command_text);
                        let _ = hist.save_default();
                        return Some(built);
                    }
                    Err(e) => carry_error = Some(e),
                }
            }
            LauncherChoice::DemoPoints { command_text } => {
                let parsed = match parse_launcher_input_with_options(&command_text, false) {
                    Ok(p) => p,
                    Err(e) => {
                        carry_error = Some(e);
                        continue;
                    }
                };
                let req = SessionRequest {
                    overrides: parsed.overrides,
                    cache_slices: parsed.cache_slices.unwrap_or(cache_slices),
                    demo: false,
                    demo_points: true,
                    startup_commands: parsed.commands,
                    post_open_panel: parsed.post_open_panel,
                    ..Default::default()
                };
                match build_session(&req) {
                    Ok(built) => {
                        let mut hist = LauncherHistory::load_default();
                        hist.record_command(&command_text);
                        let _ = hist.save_default();
                        return Some(built);
                    }
                    Err(e) => carry_error = Some(e),
                }
            }
            LauncherChoice::Open {
                dataset_text,
                profile,
                overlay_text,
                concat_idx,
                command_text,
            } => {
                carry_files = dataset_text.clone();
                let parsed = match parse_launcher_input_with_options(&command_text, false) {
                    Ok(p) => p,
                    Err(e) => {
                        carry_error = Some(e);
                        continue;
                    }
                };

                let mut datasets: Vec<PathBuf> = split_dataset_input_paths(&dataset_text)
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
                datasets.extend(parsed.extra_datasets.clone());

                let mut explicit_descriptor = None;
                let mut ui_griddes = None;
                let trimmed_overlay = overlay_text.trim();
                if !trimmed_overlay.is_empty() {
                    let p = PathBuf::from(trimmed_overlay);
                    let is_griddes = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("griddes"));
                    if is_griddes {
                        ui_griddes = Some(p);
                    } else {
                        explicit_descriptor = Some(p);
                    }
                }
                if let Some(cmd_desc) = parsed.descriptor_path.clone() {
                    explicit_descriptor = Some(cmd_desc);
                }

                let concat_axis = match concat_idx {
                    1 => Some(ConcatAxis::Time),
                    2 => Some(ConcatAxis::Ensemble),
                    3 => Some(ConcatAxis::Buffers),
                    _ => None,
                };
                let ui_overrides = CliOverrides {
                    profile,
                    griddes_file: ui_griddes,
                    concat_axis,
                    ..Default::default()
                };
                let overrides = merge_launcher_overrides(&ui_overrides, &parsed.overrides);

                let req = SessionRequest {
                    datasets,
                    explicit_descriptor,
                    overrides,
                    cache_slices: parsed.cache_slices.unwrap_or(cache_slices),
                    demo: parsed.demo,
                    demo_points: parsed.demo_points,
                    bundle_gui_launch: false,
                    startup_commands: parsed.commands,
                    post_open_panel: parsed.post_open_panel,
                };
                match build_session(&req) {
                    Ok(built) => {
                        let mut hist = LauncherHistory::load_default();
                        if !built.opened_paths.is_empty() {
                            hist.record_files(&built.opened_paths);
                        } else if !req.datasets.is_empty() {
                            hist.record_files(&req.datasets);
                        }
                        hist.record_command(&command_text);
                        let _ = hist.save_default();
                        return Some(built);
                    }
                    Err(e) => {
                        carry_error = Some(e);
                    }
                }
            }
        }
    }
}

fn show_launcher_dialog(
    parent_hwnd: Option<isize>,
    initial_files_text: &str,
    initial_error: Option<&str>,
) -> Option<LauncherChoice> {
    let _com = ComStaGuard::enter();
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);

        let hmodule = GetModuleHandleW(None).ok()?;
        let hinstance = HINSTANCE(hmodule.0);

        let class_name = w!("NcviLauncherWindowW");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(launcher_wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or(HCURSOR(std::ptr::null_mut())),
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let resolver = DescriptorResolver::with_default_search_dirs();
        let profiles: Vec<String> = list_available_profiles(resolver.search_dirs())
            .into_iter()
            .map(|e| e.name)
            .collect();
        let history = LauncherHistory::load_default();

        let state = Box::new(LauncherWindowState {
            hinstance,
            font: create_ui_message_font(),
            profiles,
            history,
            initial_files_text: initial_files_text.to_string(),
            initial_error: initial_error.unwrap_or("").to_string(),
            hwnd_dataset: HWND::default(),
            hwnd_preview: HWND::default(),
            hwnd_profile: HWND::default(),
            hwnd_overlay: HWND::default(),
            hwnd_concat: HWND::default(),
            hwnd_cmd: HWND::default(),
            hwnd_parser_status: HWND::default(),
            hwnd_error: HWND::default(),
            choice: None,
            closed: false,
        });

        let parent = hwnd_from_opt(parent_hwnd);
        let base_w = 720_i32;
        let base_h = 460_i32;
        let ref_dpi = parent.map_or(96_u32, |p| GetDpiForWindow(p).max(96));
        let win_w = scale_px(base_w, ref_dpi);
        let win_h = scale_px(base_h, ref_dpi);
        let scr_w = GetSystemMetrics(SM_CXSCREEN).max(win_w);
        let scr_h = GetSystemMetrics(SM_CYSCREEN).max(win_h);
        let pos_x = (scr_w - win_w) / 2;
        let pos_y = (scr_h - win_h) / 2;

        let state_ptr = Box::into_raw(state);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let ex_style = WS_EX_ACCEPTFILES | WS_EX_CONTROLPARENT;

        let Ok(hwnd) = CreateWindowExW(
            ex_style,
            class_name,
            w!("ncvi — Open Dataset Session"),
            style,
            pos_x.max(0),
            pos_y.max(0),
            win_w,
            win_h,
            parent,
            None,
            Some(hinstance),
            Some(state_ptr as *const c_void),
        ) else {
            let state = Box::from_raw(state_ptr);
            if !state.font.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(state.font.0));
            }
            return None;
        };

        if let Some(p) = parent {
            let _ = EnableWindow(p, false);
        }

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = UpdateWindow(hwnd);
        let focus_hwnd = (*state_ptr).hwnd_dataset;
        let _ = SetFocus(Some(focus_hwnd));

        let mut msg = MSG::default();
        loop {
            if (*state_ptr).closed {
                break;
            }
            let ret = GetMessageW(&mut msg, None, 0, 0).0;
            if ret <= 0 {
                break;
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }

        if let Some(p) = parent {
            let _ = EnableWindow(p, true);
            let _ = SetFocus(Some(p));
        }

        let mut state = Box::from_raw(state_ptr);
        if !state.font.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(state.font.0));
        }
        state.choice.take()
    }
}

unsafe fn create_ui_message_font() -> HFONT {
    let mut ncm = NONCLIENTMETRICSW {
        cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    if unsafe {
        SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            ncm.cbSize,
            Some((&mut ncm as *mut NONCLIENTMETRICSW).cast()),
            Default::default(),
        )
        .is_ok()
    } {
        unsafe { CreateFontIndirectW(&ncm.lfMessageFont) }
    } else {
        HFONT::default()
    }
}

fn scale_px(px: i32, dpi: u32) -> i32 {
    ((px as i64 * dpi.max(96) as i64) / 96) as i32
}

unsafe fn get_window_text_string(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0_u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
}

unsafe fn set_window_text_str(hwnd: HWND, text: &str) {
    let wide = to_wide_null(text);
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(wide.as_ptr())) };
}

unsafe fn set_combobox_cue_banner(combo_hwnd: HWND, hint: &str) {
    let edit_hwnd = unsafe {
        FindWindowExW(
            Some(combo_hwnd),
            None,
            w!("Edit"),
            PCWSTR::null(),
        )
        .unwrap_or_default()
    };
    if !edit_hwnd.is_invalid() {
        let hint_w = to_wide_null(hint);
        unsafe {
            SendMessageW(
                edit_hwnd,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(hint_w.as_ptr() as isize)),
            );
        }
    }
}

unsafe fn set_control_font(ctrl: HWND, font: HFONT) {
    if !font.is_invalid() {
        unsafe {
            SendMessageW(
                ctrl,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn spawn_child(
    parent: HWND,
    hinstance: HINSTANCE,
    font: HFONT,
    class_name: PCWSTR,
    text: PCWSTR,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: i32,
) -> HWND {
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name,
            text,
            WS_CHILD | WS_VISIBLE | style,
            x,
            y,
            w,
            h,
            Some(parent),
            Some(HMENU(id as isize as *mut c_void)),
            Some(hinstance),
            None,
        )
        .unwrap_or_default()
    };
    unsafe { set_control_font(hwnd, font) };
    hwnd
}

unsafe fn populate_launcher_controls(hwnd: HWND, st: &mut LauncherWindowState) {
    let dpi = unsafe { GetDpiForWindow(hwnd).max(96) };
    let sc = |v: i32| scale_px(v, dpi);
    let pad = sc(16);
    let full_w = sc(672);
    let btn_w = sc(112);
    let row_h = sc(26);
    let lbl_h = sc(18);
    let mut y = sc(14);

    if let Ok(icon_handle) = unsafe {
        LoadImageW(
            Some(st.hinstance),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE,
        )
    } {
        let icon = HICON(icon_handle.0);
        unsafe {
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(icon.0 as isize)));
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(icon.0 as isize)));
        }
    }

    // 1. Dataset section
    unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("STATIC"),
            w!("1. Dataset File(s), Glob, or Descriptor (drag & drop supported):"),
            WINDOW_STYLE(SS_NOPREFIX_U32),
            WINDOW_EX_STYLE(0),
            pad,
            y,
            full_w,
            lbl_h,
            0,
        );
    }
    y += sc(22);

    let ds_combo_w = full_w - (btn_w * 2) - sc(12);
    st.hwnd_dataset = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("COMBOBOX"),
            w!(""),
            WINDOW_STYLE(CBS_DROPDOWN as u32 | CBS_AUTOHSCROLL as u32) | WS_VSCROLL | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad,
            y,
            ds_combo_w,
            sc(200),
            IDC_DATASET_COMBO,
        )
    };
    unsafe {
        for item in &st.history.recent_files {
            let item_w = to_wide_null(item);
            SendMessageW(
                st.hwnd_dataset,
                CB_ADDSTRING,
                None,
                Some(LPARAM(item_w.as_ptr() as isize)),
            );
        }
        if !st.initial_files_text.is_empty() {
            set_window_text_str(st.hwnd_dataset, &st.initial_files_text);
        }
        set_combobox_cue_banner(
            st.hwnd_dataset,
            "Select .nc/.nc4/.toml files or paste a path / glob pattern...",
        );

        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Files..."),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad + ds_combo_w + sc(6),
            y,
            btn_w,
            row_h,
            IDC_BTN_PICK_FILES,
        );
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Zarr Folder..."),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad + ds_combo_w + btn_w + sc(12),
            y,
            btn_w,
            row_h,
            IDC_BTN_PICK_ZARR,
        );
    }
    y += sc(34);

    let diag_w = sc(144);
    st.hwnd_preview = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("STATIC"),
            w!(""),
            WINDOW_STYLE(SS_NOPREFIX_U32),
            WINDOW_EX_STYLE(0),
            pad,
            y + sc(4),
            full_w - diag_w - sc(8),
            sc(32),
            IDC_PREVIEW_LABEL,
        )
    };
    unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Diagnose / TOML..."),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad + full_w - diag_w,
            y,
            diag_w,
            row_h,
            IDC_BTN_DIAG_TOML,
        );
    }
    y += sc(40);

    // 2. Profile / Overlay / Concat section
    unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("STATIC"),
            w!("2. Profile, Overlay TOML / griddes, and Multi-File Concatenation (Optional):"),
            WINDOW_STYLE(SS_NOPREFIX_U32),
            WINDOW_EX_STYLE(0),
            pad,
            y,
            full_w,
            lbl_h,
            0,
        );
    }
    y += sc(22);

    let prof_w = sc(136);
    let concat_w = sc(146);
    let ovl_btn_w = sc(84);
    let ovl_edit_w = full_w - prof_w - concat_w - ovl_btn_w - sc(24);
    st.hwnd_profile = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("COMBOBOX"),
            w!(""),
            WINDOW_STYLE(CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad,
            y,
            prof_w,
            sc(180),
            IDC_PROFILE_COMBO,
        )
    };
    unsafe {
        let none_w = to_wide_null("(Profile: Auto)");
        SendMessageW(
            st.hwnd_profile,
            CB_ADDSTRING,
            None,
            Some(LPARAM(none_w.as_ptr() as isize)),
        );
        for p in &st.profiles {
            let pw = to_wide_null(p);
            SendMessageW(
                st.hwnd_profile,
                CB_ADDSTRING,
                None,
                Some(LPARAM(pw.as_ptr() as isize)),
            );
        }
        SendMessageW(st.hwnd_profile, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)));
    }

    let ovl_x = pad + prof_w + sc(8);
    st.hwnd_overlay = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("EDIT"),
            w!(""),
            WINDOW_STYLE(ES_AUTOHSCROLL as u32) | WS_BORDER | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            ovl_x,
            y,
            ovl_edit_w,
            row_h,
            IDC_OVERLAY_EDIT,
        )
    };
    let ovl_hint = to_wide_null("Optional overlay .toml or CDO .griddes...");
    unsafe {
        SendMessageW(
            st.hwnd_overlay,
            EM_SETCUEBANNER,
            Some(WPARAM(1)),
            Some(LPARAM(ovl_hint.as_ptr() as isize)),
        );
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Overlay..."),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            ovl_x + ovl_edit_w + sc(6),
            y,
            ovl_btn_w,
            row_h,
            IDC_BTN_PICK_OVERLAY,
        );
    }

    st.hwnd_concat = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("COMBOBOX"),
            w!(""),
            WINDOW_STYLE(CBS_DROPDOWNLIST as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad + full_w - concat_w,
            y,
            concat_w,
            sc(140),
            IDC_CONCAT_COMBO,
        )
    };
    unsafe {
        for label in [
            "Concat: Auto",
            "Concat: Time",
            "Concat: Ensemble",
            "Concat: Buffers",
        ] {
            let lw = to_wide_null(label);
            SendMessageW(
                st.hwnd_concat,
                CB_ADDSTRING,
                None,
                Some(LPARAM(lw.as_ptr() as isize)),
            );
        }
        SendMessageW(st.hwnd_concat, CB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    y += sc(40);

    // 3. Startup command pipeline / CLI flags section
    unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("STATIC"),
            w!("3. Initial Command Pipeline or CLI Flags (Optional — Ex commands or -p / -v / -t / -z / --cmap / -c):"),
            WINDOW_STYLE(SS_NOPREFIX_U32),
            WINDOW_EX_STYLE(0),
            pad,
            y,
            full_w,
            lbl_h,
            0,
        );
    }
    y += sc(22);

    st.hwnd_cmd = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("COMBOBOX"),
            w!(""),
            WINDOW_STYLE(CBS_DROPDOWN as u32 | CBS_AUTOHSCROLL as u32) | WS_VSCROLL | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad,
            y,
            full_w,
            sc(200),
            IDC_CMD_COMBO,
        )
    };
    unsafe {
        for cmd in &st.history.recent_commands {
            let cw = to_wide_null(cmd);
            SendMessageW(
                st.hwnd_cmd,
                CB_ADDSTRING,
                None,
                Some(LPARAM(cw.as_ptr() as isize)),
            );
        }
        set_combobox_cue_banner(
            st.hwnd_cmd,
            "Ex: sel lon=124..132 lat=33..40 | zoom | d hypot(u10,v10)   or   -p era5 -v t2m -z 500",
        );
    }
    y += sc(30);

    st.hwnd_parser_status = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("STATIC"),
            w!(""),
            WINDOW_STYLE(SS_NOPREFIX_U32),
            WINDOW_EX_STYLE(0),
            pad,
            y,
            full_w,
            sc(22),
            IDC_PARSER_STATUS,
        )
    };
    y += sc(26);

    st.hwnd_error = unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("STATIC"),
            w!(""),
            WINDOW_STYLE(SS_NOPREFIX_U32),
            WINDOW_EX_STYLE(0),
            pad,
            y,
            full_w,
            sc(42),
            IDC_ERROR_LABEL,
        )
    };
    y += sc(52);

    // 4. Bottom action buttons
    let action_btn_h = sc(30);
    unsafe {
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Demo (4D Grid)"),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_GROUP | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad,
            y,
            sc(126),
            action_btn_h,
            IDC_BTN_DEMO_GRID,
        );
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Demo (Points)"),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad + sc(134),
            y,
            sc(126),
            action_btn_h,
            IDC_BTN_DEMO_POINTS,
        );
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Cancel"),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad + full_w - sc(212),
            y,
            sc(100),
            action_btn_h,
            IDCANCEL.0,
        );
        spawn_child(
            hwnd,
            st.hinstance,
            st.font,
            w!("BUTTON"),
            w!("Open"),
            WINDOW_STYLE(BS_DEFPUSHBUTTON as u32) | WS_TABSTOP,
            WINDOW_EX_STYLE(0),
            pad + full_w - sc(104),
            y,
            sc(104),
            action_btn_h,
            IDOK.0,
        );
    }

    unsafe {
        if !st.initial_error.is_empty() {
            set_window_text_str(st.hwnd_error, &st.initial_error);
        }
        refresh_preview_label(st);
        refresh_parser_status(st);
    }
}

unsafe fn selected_profile(st: &LauncherWindowState) -> Option<String> {
    let idx = unsafe { SendMessageW(st.hwnd_profile, CB_GETCURSEL, None, None).0 };
    if idx <= 0 {
        None
    } else {
        st.profiles.get((idx - 1) as usize).cloned()
    }
}

unsafe fn refresh_preview_with_override(st: &LauncherWindowState, ds_override: Option<&str>) {
    let ds_text = match ds_override {
        Some(s) => s.to_string(),
        None => unsafe { get_window_text_string(st.hwnd_dataset) },
    };
    let paths: Vec<PathBuf> = split_dataset_input_paths(&ds_text)
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let prof = unsafe { selected_profile(st) };
    let ovl_text = unsafe { get_window_text_string(st.hwnd_overlay) };
    let ovl_path = (!ovl_text.trim().is_empty()).then(|| PathBuf::from(ovl_text.trim()));
    let summary = quick_probe_dataset_summary(&paths, prof.as_deref(), ovl_path.as_deref());
    unsafe { set_window_text_str(st.hwnd_preview, &summary) };
}

unsafe fn refresh_preview_label(st: &LauncherWindowState) {
    unsafe { refresh_preview_with_override(st, None) };
}

unsafe fn refresh_parser_status_with_override(st: &LauncherWindowState, cmd_override: Option<&str>) {
    let cmd_text = match cmd_override {
        Some(s) => s.to_string(),
        None => unsafe { get_window_text_string(st.hwnd_cmd) },
    };
    if cmd_text.trim().is_empty() {
        unsafe {
            set_window_text_str(
                st.hwnd_parser_status,
                "Optional: leave blank for default view, or enter Ex pipeline / CLI flags.",
            );
        }
        return;
    }
    match parse_launcher_input_with_options(&cmd_text, false) {
        Ok(parsed) => {
            let msg = if parsed.summary_steps.is_empty() {
                "Ready (no commands)".to_string()
            } else {
                format!(
                    "Parsed {} step(s): {}",
                    parsed.summary_steps.len(),
                    parsed.summary_steps.join(" -> ")
                )
            };
            unsafe { set_window_text_str(st.hwnd_parser_status, &msg) };
        }
        Err(err) => {
            unsafe { set_window_text_str(st.hwnd_parser_status, &format!("Syntax error: {err}")) };
        }
    }
}

unsafe fn refresh_parser_status(st: &LauncherWindowState) {
    unsafe { refresh_parser_status_with_override(st, None) };
}

unsafe fn handle_diagnose_toml_button(hwnd: HWND, st: &mut LauncherWindowState) {
    let ds_text = unsafe { get_window_text_string(st.hwnd_dataset) };
    let paths: Vec<PathBuf> = split_dataset_input_paths(&ds_text)
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let prof = unsafe { selected_profile(st) };
    let ovl_text = unsafe { get_window_text_string(st.hwnd_overlay) };
    let ovl_path = (!ovl_text.trim().is_empty()).then(|| PathBuf::from(ovl_text.trim()));

    match diagnose_and_emit_toml_for_paths(&paths, prof.as_deref(), ovl_path.as_deref()) {
        Ok((report, toml_src)) => {
            let default_toml = paths
                .first()
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
                .map_or_else(|| "fix.toml".to_string(), |s| format!("{s}_overlay.toml"));
            if let Some(save_path) =
                pick_save_export_path(Some(hwnd.0 as isize), &default_toml, true)
            {
                if let Err(e) = fs::write(&save_path, toml_src.as_bytes()) {
                    show_error_box(
                        Some(hwnd.0 as isize),
                        "ncvi — Failed to Save TOML",
                        &format!("Could not write '{}': {e}", save_path.display()),
                    );
                    return;
                }
                unsafe {
                    set_window_text_str(st.hwnd_overlay, &save_path.to_string_lossy());
                    set_window_text_str(
                        st.hwnd_error,
                        &format!(
                            "Saved diagnostic TOML -> {} (edit any \"unknown\" fields, then click Open)",
                            save_path.display()
                        ),
                    );
                    refresh_preview_label(st);
                }
            } else {
                let preview: String = report.lines().take(28).collect::<Vec<_>>().join("\n");
                show_info_box(Some(hwnd.0 as isize), "ncvi — Dataset Diagnosis", &preview);
            }
        }
        Err(err) => {
            unsafe { set_window_text_str(st.hwnd_error, &err) };
        }
    }
}

unsafe fn accept_dropped_files(hdrop: HDROP, st: &mut LauncherWindowState) {
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let needed = unsafe { DragQueryFileW(hdrop, idx, None) };
        if needed == 0 {
            continue;
        }
        let mut buf = vec![0_u16; (needed as usize) + 1];
        let written = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
        if written > 0 {
            paths.push(PathBuf::from(String::from_utf16_lossy(
                &buf[..written as usize],
            )));
        }
    }
    unsafe { DragFinish(hdrop) };

    if !paths.is_empty() {
        let joined = format_dataset_input_paths(&paths);
        unsafe {
            set_window_text_str(st.hwnd_dataset, &joined);
            set_window_text_str(st.hwnd_error, "");
            refresh_preview_label(st);
        }
    }
}

unsafe extern "system" fn launcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        let state_ptr = cs.lpCreateParams as *mut LauncherWindowState;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
            DragAcceptFiles(hwnd, true);
            if let Some(st) = state_ptr.as_mut() {
                populate_launcher_controls(hwnd, st);
            }
        }
        return LRESULT(0);
    }

    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut LauncherWindowState };
    let Some(st) = (unsafe { state_ptr.as_mut() }) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    match msg {
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut c_void);
            unsafe { accept_dropped_files(hdrop, st) };
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let child = HWND(lparam.0 as *mut c_void);
            let hdc = HDC(wparam.0 as *mut c_void);
            unsafe {
                SetBkMode(hdc, TRANSPARENT);
                if child == st.hwnd_error {
                    SetTextColor(hdc, COLORREF(0x0020_20B8));
                } else if child == st.hwnd_preview || child == st.hwnd_parser_status {
                    SetTextColor(hdc, COLORREF(0x0058_4838));
                } else {
                    SetTextColor(hdc, COLORREF(0x0018_1818));
                }
            }
            LRESULT(unsafe { GetSysColorBrush(COLOR_BTNFACE) }.0 as isize)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u16;

            match id {
                x if x == IDOK.0 && code == BN_CLICKED_U16 => {
                    let dataset_text = unsafe { get_window_text_string(st.hwnd_dataset) };
                    let command_text = unsafe { get_window_text_string(st.hwnd_cmd) };
                    if let Err(err) = parse_launcher_input_with_options(&command_text, false) {
                        unsafe { set_window_text_str(st.hwnd_error, &err) };
                        return LRESULT(0);
                    }
                    let profile = unsafe { selected_profile(st) };
                    let overlay_text = unsafe { get_window_text_string(st.hwnd_overlay) };
                    let concat_idx = unsafe {
                        SendMessageW(st.hwnd_concat, CB_GETCURSEL, None, None).0.max(0) as usize
                    };
                    st.choice = Some(LauncherChoice::Open {
                        dataset_text,
                        profile,
                        overlay_text,
                        concat_idx,
                        command_text,
                    });
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                x if x == IDCANCEL.0 && code == BN_CLICKED_U16 => {
                    st.choice = None;
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                IDC_BTN_DEMO_GRID if code == BN_CLICKED_U16 => {
                    let command_text = unsafe { get_window_text_string(st.hwnd_cmd) };
                    st.choice = Some(LauncherChoice::DemoGrid { command_text });
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                IDC_BTN_DEMO_POINTS if code == BN_CLICKED_U16 => {
                    let command_text = unsafe { get_window_text_string(st.hwnd_cmd) };
                    st.choice = Some(LauncherChoice::DemoPoints { command_text });
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                IDC_BTN_PICK_FILES if code == BN_CLICKED_U16 => {
                    let files = pick_dataset_files(Some(hwnd.0 as isize));
                    if !files.is_empty() {
                        unsafe {
                            set_window_text_str(st.hwnd_dataset, &format_dataset_input_paths(&files));
                            set_window_text_str(st.hwnd_error, "");
                            refresh_preview_label(st);
                        }
                    }
                    LRESULT(0)
                }
                IDC_BTN_PICK_ZARR if code == BN_CLICKED_U16 => {
                    if let Some(dir) = pick_zarr_folder(Some(hwnd.0 as isize)) {
                        unsafe {
                            set_window_text_str(st.hwnd_dataset, &dir.to_string_lossy());
                            set_window_text_str(st.hwnd_error, "");
                            refresh_preview_label(st);
                        }
                    }
                    LRESULT(0)
                }
                IDC_BTN_PICK_OVERLAY if code == BN_CLICKED_U16 => {
                    if let Some(file) = pick_overlay_file(Some(hwnd.0 as isize)) {
                        unsafe {
                            set_window_text_str(st.hwnd_overlay, &file.to_string_lossy());
                            refresh_preview_label(st);
                        }
                    }
                    LRESULT(0)
                }
                IDC_BTN_DIAG_TOML if code == BN_CLICKED_U16 => {
                    unsafe { handle_diagnose_toml_button(hwnd, st) };
                    LRESULT(0)
                }
                IDC_DATASET_COMBO if code == CBN_EDITCHANGE as u16 => {
                    unsafe { refresh_preview_label(st) };
                    LRESULT(0)
                }
                IDC_DATASET_COMBO if code == CBN_SELCHANGE as u16 => {
                    let sel = unsafe { SendMessageW(st.hwnd_dataset, CB_GETCURSEL, None, None).0 };
                    let picked = (sel >= 0)
                        .then(|| st.history.recent_files.get(sel as usize).map(String::as_str))
                        .flatten();
                    unsafe { refresh_preview_with_override(st, picked) };
                    LRESULT(0)
                }
                IDC_PROFILE_COMBO if code == CBN_SELCHANGE as u16 => {
                    unsafe { refresh_preview_label(st) };
                    LRESULT(0)
                }
                IDC_CMD_COMBO if code == CBN_EDITCHANGE as u16 => {
                    unsafe { refresh_parser_status(st) };
                    LRESULT(0)
                }
                IDC_CMD_COMBO if code == CBN_SELCHANGE as u16 => {
                    let sel = unsafe { SendMessageW(st.hwnd_cmd, CB_GETCURSEL, None, None).0 };
                    let picked = (sel >= 0)
                        .then(|| st.history.recent_commands.get(sel as usize).map(String::as_str))
                        .flatten();
                    unsafe { refresh_parser_status_with_override(st, picked) };
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_CLOSE => {
            st.choice = None;
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            st.closed = true;
            LRESULT(0)
        }
        WM_NCDESTROY => {
            st.closed = true;
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
