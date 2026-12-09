use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Mutex;

use objc2::ffi;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, ProtocolObject, Sel};
use objc2::{ClassType, sel};
use objc2_app_kit::{
    NSAboutPanelOptionApplicationIcon, NSAboutPanelOptionApplicationName,
    NSAboutPanelOptionApplicationVersion, NSAboutPanelOptionCredits, NSAboutPanelOptionKey,
    NSAboutPanelOptionVersion, NSApplication, NSColor, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSImage, NSLinkAttributeName, NSMutableParagraphStyle,
    NSParagraphStyleAttributeName, NSTextAlignment,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedString, NSAttributedStringKey, NSBundle,
    NSMutableAttributedString, NSMutableDictionary, NSString, NSURL, ns_string,
};
use winit::event_loop::EventLoopProxy;

use super::AppUserEvent;

static EVENT_PROXY: Mutex<Option<EventLoopProxy<AppUserEvent>>> = Mutex::new(None);

const REPO_URL: &str = "https://github.com/jonghun/ncvi";

unsafe extern "C" fn handle_application_open_urls(
    _this: *mut AnyObject,
    _cmd: Sel,
    _app: *mut AnyObject,
    urls: *const NSArray<NSURL>,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if urls.is_null() {
            return;
        }
        // SAFETY: AppKit supplies a valid `NSArray<NSURL *> *` for the duration of this callback.
        let urls = unsafe { &*urls };
        let mut paths = Vec::new();
        for i in 0..urls.len() {
            let url = unsafe { urls.objectAtIndex(i) };
            if let Some(ns_path) = unsafe { url.path() } {
                let s = ns_path.to_string();
                if !s.is_empty() {
                    paths.push(PathBuf::from(s));
                }
            }
        }
        if !paths.is_empty()
            && let Ok(guard) = EVENT_PROXY.lock()
            && let Some(ref proxy) = *guard
        {
            let _ = proxy.send_event(AppUserEvent::OpenPaths(paths));
        }
    }));
}

unsafe extern "C" fn handle_order_front_about_panel(
    _this: *mut AnyObject,
    _cmd: Sel,
    _sender: *mut AnyObject,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        show_about_panel(mtm);
    }));
}

pub fn install_open_urls_handler(proxy: EventLoopProxy<AppUserEvent>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if let Ok(mut guard) = EVENT_PROXY.lock() {
        *guard = Some(proxy);
    }
    let app = NSApplication::sharedApplication(mtm);
    let Some(delegate) = (unsafe { app.delegate() }) else {
        return;
    };
    let obj_ptr = Retained::as_ptr(&delegate).cast::<ffi::objc_object>();
    // SAFETY: Winit requires `app.delegate()` to remain its own `WinitApplicationDelegate` instance;
    // adding methods directly onto that class preserves Winit's delegate identity.
    unsafe {
        let cls_ptr = ffi::object_getClass(obj_ptr).cast_mut();
        if cls_ptr.is_null() {
            return;
        }
        let open_imp: Imp = std::mem::transmute::<
            unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *const NSArray<NSURL>),
            Imp,
        >(handle_application_open_urls);
        let _ = ffi::class_addMethod(
            cls_ptr,
            sel!(application:openURLs:).as_ptr(),
            Some(open_imp),
            c"v@:@@".as_ptr(),
        );

        let about_imp: Imp = std::mem::transmute::<
            unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
            Imp,
        >(handle_order_front_about_panel);
        let _ = ffi::class_addMethod(
            cls_ptr,
            sel!(ncviOrderFrontAboutPanel:).as_ptr(),
            Some(about_imp),
            c"v@:@".as_ptr(),
        );
    }
}

pub fn configure_macos_app_menu() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);

    unsafe {
        if NSBundle::mainBundle().bundleIdentifier().is_none()
            && let Some(icon) = load_fallback_app_icon()
        {
            app.setApplicationIconImage(Some(&icon));
        }

        let Some(delegate) = app.delegate() else {
            return;
        };
        let Some(main_menu) = app.mainMenu() else {
            return;
        };
        let Some(app_item) = main_menu.itemAtIndex(0) else {
            return;
        };
        let Some(app_submenu) = app_item.submenu() else {
            return;
        };

        let std_sel = sel!(orderFrontStandardAboutPanel:);
        let custom_sel = sel!(ncviOrderFrontAboutPanel:);
        let count = app_submenu.numberOfItems();
        for idx in 0..count {
            if let Some(item) = app_submenu.itemAtIndex(idx) {
                let act = item.action();
                if act == Some(std_sel) || act == Some(custom_sel) {
                    item.setTitle(ns_string!("About ncvi"));
                    let target_ref: &AnyObject =
                        &*(Retained::as_ptr(&delegate).cast::<AnyObject>());
                    item.setTarget(Some(target_ref));
                    item.setAction(Some(custom_sel));
                    break;
                }
            }
        }
    }
}

fn load_fallback_app_icon() -> Option<Retained<NSImage>> {
    let mut candidates = Vec::new();
    if let Ok(raw_exe) = std::env::current_exe() {
        let exe = fs::canonicalize(&raw_exe).unwrap_or(raw_exe);
        if let Some(macos_dir) = exe.parent() {
            if let Some(contents_dir) = macos_dir.parent() {
                candidates.push(contents_dir.join("Resources").join("AppIcon.icns"));
            }
            if let Some(repo_root) = macos_dir.parent().and_then(|p| p.parent()) {
                candidates.push(repo_root.join("assets").join("ncvi-1024.png"));
            }
        }
    }
    candidates.push(PathBuf::from("assets/ncvi-1024.png"));

    for path in candidates {
        if path.is_file()
            && let Some(path_str) = path.to_str()
        {
            let ns_path = NSString::from_str(path_str);
            let img = unsafe { NSImage::initWithContentsOfFile(NSImage::alloc(), &ns_path) };
            if img.is_some() {
                return img;
            }
        }
    }
    None
}

fn append_styled_segment(
    dest: &mut NSMutableAttributedString,
    text: &str,
    font: &NSFont,
    color: &NSColor,
    para: &NSMutableParagraphStyle,
    link_url: Option<&NSURL>,
) {
    unsafe {
        let mut attrs: Retained<NSMutableDictionary<NSAttributedStringKey, AnyObject>> =
            NSMutableDictionary::new();
        let font_obj: &AnyObject = &*((font as *const NSFont).cast::<AnyObject>());
        let color_obj: &AnyObject = &*((color as *const NSColor).cast::<AnyObject>());
        let para_obj: &AnyObject =
            &*((para as *const NSMutableParagraphStyle).cast::<AnyObject>());
        attrs.setObject_forKey(font_obj, ProtocolObject::from_ref(NSFontAttributeName));
        attrs.setObject_forKey(
            color_obj,
            ProtocolObject::from_ref(NSForegroundColorAttributeName),
        );
        attrs.setObject_forKey(
            para_obj,
            ProtocolObject::from_ref(NSParagraphStyleAttributeName),
        );
        if let Some(url) = link_url {
            let url_obj: &AnyObject = &*((url as *const NSURL).cast::<AnyObject>());
            attrs.setObject_forKey(url_obj, ProtocolObject::from_ref(NSLinkAttributeName));
        }

        let ns_text = NSString::from_str(text);
        let seg = NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &ns_text,
            Some(&attrs),
        );
        dest.appendAttributedString(&seg);
    }
}

fn build_about_credits() -> Retained<NSMutableAttributedString> {
    unsafe {
        let mut credits = NSMutableAttributedString::new();

        let para = NSMutableParagraphStyle::new();
        para.setAlignment(NSTextAlignment::Center);
        para.setLineSpacing(2.0);
        para.setParagraphSpacing(7.0);

        let body_font = NSFont::systemFontOfSize(11.5);
        let small_font = NSFont::systemFontOfSize(10.5);
        let primary_col = NSColor::labelColor();
        let secondary_col = NSColor::secondaryLabelColor();

        append_styled_segment(
            &mut credits,
            "NetCDF Visualizer — native macOS Metal GPU interactive visualizer and Unix CLI tool for NetCDF-3/4 and Zarr (v2/v3) meteorological and climate datasets.\n",
            &body_font,
            &primary_col,
            &para,
            None,
        );

        let author_line = format!("Author: {}\n", env!("CARGO_PKG_AUTHORS"));
        append_styled_segment(
            &mut credits,
            &author_line,
            &body_font,
            &primary_col,
            &para,
            None,
        );

        let repo_ns = NSString::from_str(REPO_URL);
        let repo_url = NSURL::URLWithString(&repo_ns);
        append_styled_segment(
            &mut credits,
            &format!("{REPO_URL}\n"),
            &small_font,
            &primary_col,
            &para,
            repo_url.as_deref(),
        );

        append_styled_segment(
            &mut credits,
            "Backends: Apple Metal (wgpu) · Unidata NetCDF-C / HDF5 · Zarr (zarrs)\n",
            &small_font,
            &secondary_col,
            &para,
            None,
        );

        append_styled_segment(
            &mut credits,
            "License: GNU General Public License v3.0 only (GPL-3.0-only)\nThis is free software: you are free to change and redistribute it under GPL-3.0-only. There is NO WARRANTY, to the extent permitted by law.\nSee bundled LICENSE and THIRD_PARTY_NOTICES, or run :help in ncvi.",
            &small_font,
            &secondary_col,
            &para,
            None,
        );

        credits
    }
}

fn show_about_panel(mtm: MainThreadMarker) {
    let app = NSApplication::sharedApplication(mtm);
    unsafe {
        let mut opts: Retained<NSMutableDictionary<NSAboutPanelOptionKey, AnyObject>> =
            NSMutableDictionary::new();

        let app_name = ns_string!("ncvi");
        let app_ver = NSString::from_str(env!("CARGO_PKG_VERSION"));
        let arch_tag = match std::env::consts::ARCH {
            "aarch64" => "arm64 · Metal",
            other => other,
        };
        let build_ver = NSString::from_str(arch_tag);
        let copyright =
            ns_string!("Copyright © 2026 Jonghun Jin. Licensed under GPL-3.0-only.");
        let credits = build_about_credits();

        opts.setObject_forKey(
            &*((app_name as *const NSString).cast::<AnyObject>()),
            ProtocolObject::from_ref(NSAboutPanelOptionApplicationName),
        );
        opts.setObject_forKey(
            &*((&*app_ver as *const NSString).cast::<AnyObject>()),
            ProtocolObject::from_ref(NSAboutPanelOptionApplicationVersion),
        );
        opts.setObject_forKey(
            &*((&*build_ver as *const NSString).cast::<AnyObject>()),
            ProtocolObject::from_ref(NSAboutPanelOptionVersion),
        );
        opts.setObject_forKey(
            &*((&*credits as *const NSMutableAttributedString).cast::<AnyObject>()),
            ProtocolObject::from_ref(NSAboutPanelOptionCredits),
        );
        opts.setObject_forKey(
            &*((copyright as *const NSString).cast::<AnyObject>()),
            ProtocolObject::from_ref(ns_string!("Copyright")),
        );

        let fallback_icon = if NSBundle::mainBundle().bundleIdentifier().is_none() {
            load_fallback_app_icon()
        } else {
            None
        };
        if let Some(ref icon) = fallback_icon {
            opts.setObject_forKey(
                &*((&**icon as *const NSImage).cast::<AnyObject>()),
                ProtocolObject::from_ref(NSAboutPanelOptionApplicationIcon),
            );
        }

        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        app.orderFrontStandardAboutPanelWithOptions(&opts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_credits_contains_author_license_and_repo() {
        let credits = build_about_credits();
        let plain = credits.string().to_string();
        assert!(plain.contains("NetCDF Visualizer"));
        assert!(plain.contains(env!("CARGO_PKG_AUTHORS")));
        assert!(plain.contains("GPL-3.0-only"));
        assert!(plain.contains("NO WARRANTY"));
        assert!(plain.contains(REPO_URL));
        assert!(plain.contains("Apple Metal"));
    }
}
