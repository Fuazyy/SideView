// Opt-in integration test. The source stays behind other windows, controls stay hidden,
// and input messages go directly to our preview. No global shortcuts or hooks.
use super::*;
use windows_sys::Win32::Graphics::Dwm::DwmFlush;

fn xy(x: i32, y: i32) -> LPARAM {
    ((y as u16 as isize) << 16) | x as u16 as isize
}

fn bounds(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut r);
    }
    r
}

// Sample one pixel of the synthetic preview, including its layered surface.
fn pixel(hwnd: HWND, x: f64, y: f64) -> u32 {
    unsafe {
        let r = bounds(hwnd);
        let x = r.left + ((r.right - r.left) as f64 * x) as i32;
        let y = r.top + ((r.bottom - r.top) as f64 * y) as i32;
        UpdateWindow(hwnd);
        DwmFlush();
        DwmFlush();
        let dc = GetDC(null_mut());
        let mem = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, 1, 1);
        let old = SelectObject(mem, bitmap);
        BitBlt(mem, 0, 0, 1, 1, dc, x, y, SRCCOPY | CAPTUREBLT);
        let value = GetPixel(mem, 0, 0);
        SelectObject(mem, old);
        DeleteObject(bitmap);
        DeleteDC(mem);
        ReleaseDC(null_mut(), dc);
        value
    }
}

#[test]
#[ignore = "requires an unlocked desktop and briefly displays a test preview"]
fn live_editing() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let mut frame = RECT {
            right: 640,
            bottom: 360,
            ..Default::default()
        };
        AdjustWindowRectExForDpi(&mut frame, WS_OVERLAPPEDWINDOW, 0, 0, GetDpiForSystem());
        let class = WNDCLASSW {
            lpfnWndProc: Some(DefWindowProcW),
            hInstance: instance,
            lpszClassName: w!("Sideview.Pattern"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let src = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("Test stream"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            frame.right - frame.left,
            frame.bottom - frame.top,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        assert!(!src.is_null());
        SetWindowPos(
            src,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        UpdateWindow(src);
        DwmFlush();
        let dc = GetDC(src);
        // Cool blue background, green top-left, red bottom-right.
        for (l, t, r, b, color) in [
            (0, 0, 640, 360, 0x904020),
            (0, 0, 320, 180, 0x208020),
            (320, 180, 640, 360, 0x202090),
        ] {
            let brush = CreateSolidBrush(color);
            FillRect(
                dc,
                &RECT {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                },
                brush,
            );
            DeleteObject(brush);
        }
        ReleaseDC(src, dc);
        GdiFlush();

        let overlay = Overlay::create(instance).unwrap();
        let preview = overlay.hwnd;
        let (hwnd, scale) = ui::create(instance, Some(window_proc)).unwrap();
        let app = App {
            hwnd,
            overlay,
            dpi: Cell::new(scale),
            hover: Cell::new(null_mut()),
            source: RefCell::new(Some(Source::test_window(src))),
            watch: RefCell::new(None),
            settings: Cell::new(Settings::default()),
            status: Cell::new(Status::Showing),
            hotkeys: Shortcuts::default(),
            drawing: crate::drawing::Drawing::default(),
            editor: Editor::default(),
        };
        for window in [hwnd, preview] {
            SetWindowLongPtrW(window, GWLP_USERDATA, (&raw const app) as isize);
        }
        ui::controls(hwnd, app.dpi.get(), true).unwrap();
        ui::refresh(&app);
        app.update();
        assert!(IsWindowVisible(preview) != 0);
        let r = bounds(preview);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let point = POINT {
            x: r.left + w / 2,
            y: r.top + h / 2,
        };
        assert_ne!(WindowFromPoint(point), preview);
        let green = pixel(preview, 0.25, 0.25);
        let red = pixel(preview, 0.75, 0.75);
        println!("Baseline {green:06x} {red:06x}");
        assert!(
            (green >> 8 & 255) > 85
                && (green & 255) < 65
                && (red & 255) > 95
                && (red >> 8 & 255) < 65
        );

        let slider = GetDlgItem(hwnd, ui::ZOOM as i32);
        SendMessageW(slider, WM_KEYDOWN, VK_END as usize, 1);
        assert_eq!(app.settings.get().crop.zoom, 400);
        SendMessageW(slider, WM_KEYDOWN, VK_HOME as usize, 1);
        assert_eq!(app.settings.get().crop.zoom, 100);

        app.hotkey(4);
        assert_eq!(WindowFromPoint(point), preview, "editor mouse input");
        SendMessageW(
            preview,
            WM_MOUSEWHEEL,
            1200 << 16,
            xy(r.left + 2, r.top + 2),
        );
        assert_eq!(app.settings.get().crop.zoom, 200);
        assert_eq!(
            SendMessageW(slider, TBM_GETPOS, 0, 0),
            200,
            "slider matches wheel"
        );
        let zoom = pixel(preview, 0.9, 0.9);
        println!("Zoom {zoom:06x}");
        assert_eq!(zoom, green, "2x anchor and upscaling");
        SendMessageW(preview, WM_LBUTTONDOWN, 5, xy(w / 2, h / 2));
        SendMessageW(preview, WM_LBUTTONUP, 4, xy(-w, -h));
        assert_eq!(pixel(preview, 0.1, 0.1), red, "Shift-drag pan");

        app.command(ui::RESET);
        app.command(ui::CROP);
        SendMessageW(preview, WM_LBUTTONDOWN, 1, xy(w / 2, h / 2));
        SendMessageW(preview, WM_MOUSEMOVE, 1, xy(w - 2, h - 2));
        let dimmed = pixel(preview, 0.25, 0.25);
        println!("Selection mask {dimmed:06x}");
        assert!((dimmed >> 8 & 255) < 90, "the discarded area is shaded");
        assert_eq!(pixel(preview, 0.75, 0.75), red, "the selection stays clear");
        SendMessageW(preview, WM_LBUTTONUP, 0, xy(w - 2, h - 2));
        assert!(app.settings.get().crop.cropped());
        assert_eq!(pixel(preview, 0.08, 0.08), red, "crop fills preview");
        app.command(ui::RESET);
        assert_eq!(pixel(preview, 0.25, 0.25), green);
        SendMessageW(preview, WM_LBUTTONDOWN, 1, xy(50, 20));
        SendMessageW(preview, WM_MOUSEMOVE, 1, xy(10, 55));
        SendMessageW(preview, WM_LBUTTONUP, 0, xy(50, 20));
        let moved = bounds(preview);
        assert_eq!((moved.left, moved.top), (r.left - 40, r.top + 35));
        SendMessageW(preview, WM_RBUTTONUP, 0, 0);
        assert_ne!(
            WindowFromPoint(point),
            preview,
            "locked overlay ignores clicks"
        );
        app.hotkey(2);
        assert!(app.settings.get().position.is_none());
        app.transparency(100);
        app.set_mode(Mode::Move);
        assert!(IsWindowVisible(preview) != 0);
        app.set_mode(Mode::Locked);
        let mut alpha = 255;
        assert_ne!(
            GetLayeredWindowAttributes(preview, null_mut(), &mut alpha, null_mut()),
            0
        );
        assert_eq!(alpha, 0);
        app.overlay.hide();
        DestroyWindow(hwnd);
        DestroyWindow(src);
    }
}

#[test]
fn control_panel_fits_short_work_areas() {
    let work = RECT {
        right: 1366,
        bottom: 708,
        ..Default::default()
    };
    let (width, height, scale) = ui::window_size(144, work);
    assert!(width <= work.right && height <= work.bottom && scale < 144);
}
