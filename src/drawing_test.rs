use super::*;
use crate::{
    drawing::{Activity, ZoneMode},
    ui::draw,
};
use windows_sys::Win32::Graphics::Dwm::DwmFlush;

fn xy(x: i32, y: i32) -> LPARAM {
    ((y as u16 as isize) << 16) | x as u16 as isize
}

// Check the actual region, since a topmost controller could mask a broken
// cutout in WindowFromPoint alone. An unset region means a full rectangle.
fn region_contains(hwnd: HWND, point: POINT) -> bool {
    unsafe {
        let mut bounds = RECT::default();
        assert_ne!(GetWindowRect(hwnd, &mut bounds), 0);
        assert_ne!(PtInRect(&bounds, point), 0);
        let region = CreateRectRgn(0, 0, 0, 0);
        assert!(!region.is_null());
        let inside = GetWindowRgn(hwnd, region) == RGN_ERROR
            || PtInRegion(region, point.x - bounds.left, point.y - bounds.top) != 0;
        DeleteObject(region);
        inside
    }
}

fn check_draw_panel(app: &App, dot: POINT) {
    let d = &app.drawing;
    let panel = app.hwnd;
    let input = d.input.hwnd();
    let ink = d.surfaces().1;
    let brush = d.brush.get();
    unsafe {
        let mut initial = RECT::default();
        assert_ne!(GetWindowRect(panel, &mut initial), 0);
        assert_eq!(IsWindowVisible(panel), 0);
        let swatch = GetDlgItem(panel, (draw::SWATCH + 1) as i32);
        let position = |x| {
            assert_ne!(
                SetWindowPos(
                    panel,
                    HWND_TOPMOST,
                    x,
                    10,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW,
                ),
                0
            );
            let mut button = RECT::default();
            assert_ne!(GetWindowRect(swatch, &mut button), 0);
            let center = POINT {
                x: (button.left + button.right) / 2,
                y: (button.top + button.bottom) / 2,
            };
            let mut client = POINT::default();
            assert_ne!(ClientToScreen(panel, &mut client), 0);
            let title = POINT {
                x: center.x,
                y: (10 + client.y) / 2,
            };
            assert!(!region_contains(input, center));
            assert!(!region_contains(input, title));
            assert_eq!(WindowFromPoint(center), swatch);
            assert_eq!(WindowFromPoint(title), panel);
            center
        };
        let old = position(110);
        assert!(!region_contains(ink, dot));
        assert_ne!(brush.color, draw::PALETTE[1]);
        SendMessageW(swatch, BM_CLICK, 0, 0);
        assert_eq!(d.brush.get().color, draw::PALETTE[1]);
        assert_eq!(d.activity.get(), Activity::Draw);

        // Move the controller without drawing another frame.
        let new = position(dot.x + 30);
        assert!(region_contains(ink, dot));
        assert!(region_contains(input, old));
        assert_eq!(WindowFromPoint(old), input);
        assert_eq!(WindowFromPoint(dot), input);
        d.brush.set(brush);
        SetWindowPos(
            panel,
            null_mut(),
            initial.left,
            initial.top,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER | SWP_HIDEWINDOW,
        );
        assert!(region_contains(input, new));
        assert_eq!(WindowFromPoint(new), input);
    }
}

#[test]
#[ignore = "briefly displays synthetic layered windows on a Windows desktop"]
fn interactive_drawing() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let (hwnd, scale) = ui::create(instance, Some(window_proc)).unwrap();
        let sandbox = std::env::temp_dir().join(format!("sideview-test-{}", rand::random::<u64>()));
        let app = App {
            hwnd,
            overlay: Overlay::create(instance).unwrap(),
            dpi: Cell::new(scale),
            hover: Cell::new(null_mut()),
            source: RefCell::new(None),
            watch: RefCell::new(None),
            settings: Cell::new(Settings::default()),
            status: Cell::new(Status::Idle),
            hotkeys: Shortcuts::layout_fixture(),
            drawing: drawing::Drawing::load(Some(&sandbox)),
            editor: Editor::default(),
        };
        let d = &app.drawing;
        for win in [hwnd, app.overlay.hwnd] {
            SetWindowLongPtrW(win, GWLP_USERDATA, (&raw const app) as isize);
        }
        ui::controls(hwnd, scale, true).unwrap();
        ui::refresh(&app);
        let click = |id: usize| {
            SendMessageW(GetDlgItem(hwnd, id as i32), BM_CLICK, 0, 0);
        };
        let visible = |id: usize| {
            GetWindowLongW(GetDlgItem(hwnd, id as i32), GWL_STYLE) as u32 & WS_VISIBLE != 0
        };
        assert!(visible(ui::DRAWING) && !visible(draw::WIDTH));
        click(ui::DRAWING);
        assert!(visible(draw::SELECT) && visible(draw::WIDTH) && !visible(ui::PICK));
        use ui::friends;
        click(draw::FRIENDS);
        assert!(visible(friends::CREATE) && !visible(draw::SOLO));
        let password = GetDlgItem(hwnd, friends::PASSWORD as i32);
        let name = GetDlgItem(hwnd, friends::NAME as i32);
        assert_ne!(
            GetWindowLongW(password, GWL_STYLE) as u32 & ES_PASSWORD as u32,
            0
        );
        SetWindowTextW(name, wide("Player").as_ptr());
        SetWindowTextW(password, wide("short").as_ptr());
        click(friends::CREATE);
        assert!(d.warning.get() && d.link.borrow().is_none());
        click(friends::BACK);
        assert_eq!(GetWindowTextLengthW(password), 0);
        assert!(visible(draw::SOLO));
        click(draw::KEYS);
        assert!(visible(ui::RECORD + 7) && !visible(draw::TIP));
        click(ui::CANCEL_KEYS);
        assert!(visible(draw::TIP));
        click(draw::TOOL + 3);
        click(draw::SWATCH + 2);
        click(draw::TIP);
        for (id, pos) in [(draw::WIDTH, 14), (draw::OPACITY, 85), (draw::FADE, 4)] {
            let slider = GetDlgItem(hwnd, id as i32);
            SendMessageW(slider, TBM_SETPOS, 1, pos);
            SendMessageW(hwnd, WM_HSCROLL, 0, slider as LPARAM);
        }
        assert_eq!(
            d.brush.get(),
            ink::Brush {
                tool: ink::Tool::Arrow,
                color: draw::PALETTE[2],
                width: 14,
                opacity: 85,
                square: true,
                fade_ms: 2000
            }
        );
        click(draw::SELECT);
        let input = d.input.hwnd();
        assert_eq!(d.activity.get(), Activity::Select);
        SendMessageW(input, WM_LBUTTONDOWN, 1, xy(370, 250));
        SendMessageW(input, WM_MOUSEMOVE, 1, xy(78, 80));
        SendMessageW(input, WM_LBUTTONUP, 0, xy(50, 70));
        assert!(d.input.hwnd().is_null());
        let r = d.zone().unwrap();
        assert_eq!([r.left, r.top, r.right, r.bottom], [50, 70, 370, 250]);
        app.hotkey(5);
        let input = d.input.hwnd();
        assert!(!input.is_null());
        assert_eq!(WindowFromPoint(POINT { x: 90, y: 120 }), input);
        SendMessageW(input, WM_LBUTTONDOWN, 1, xy(40, 50));
        SendMessageW(input, WM_LBUTTONUP, 0, xy(100, 100));
        app.paint_ink();
        let ink_window = || d.surfaces().0;
        let surface = ink_window();
        assert!(!surface.is_null());
        assert_ne!(
            GetWindowLongW(surface, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT,
            0
        );
        assert_eq!(WindowFromPoint(POINT { x: 90, y: 120 }), input);
        click(draw::UNDO);
        app.paint_ink();
        assert!(IsWindow(surface) == 0);
        click(draw::REDO);
        app.paint_ink();
        assert!(!ink_window().is_null());
        click(draw::ERASE);
        app.paint_ink();
        assert!(ink_window().is_null());
        SendMessageW(input, WM_KEYDOWN, VK_ESCAPE as usize, 0);
        assert!(d.input.hwnd().is_null());
        // Feed a real stroke through solo mode, including the wire codec.
        // A dot at (240, 45) in a 320 x 180 zone lands at (75%, 25%).
        let hotkey = |id| {
            SendMessageW(hwnd, WM_HOTKEY, id, 0);
        };
        hotkey(6);
        assert!(d.incoming_hidden());
        click(draw::SOLO);
        assert!(d.solo.get() && !d.incoming_hidden());
        assert!(d.link.borrow().is_none());
        assert_eq!(IsWindowEnabled(GetDlgItem(hwnd, draw::HOST as i32)), 0);
        app.command(draw::HOST);
        assert!(d.link.borrow().is_none());
        let current = d.brush.get();
        d.brush.set(ink::Brush {
            width: 14,
            ..Default::default()
        });
        hotkey(5);
        let input = d.input.hwnd();
        SendMessageW(input, WM_LBUTTONDOWN, 1, xy(240, 45));
        SendMessageW(input, WM_LBUTTONUP, 0, xy(240, 45));
        app.paint_ink();
        let (local, remote) = d.surfaces();
        assert!(!local.is_null() && !remote.is_null());
        let mut bounds = RECT::default();
        GetWindowRect(remote, &mut bounds);
        let screen = overlay::display();
        let target = POINT {
            x: screen.right * 3 / 4,
            y: screen.bottom / 4,
        };
        assert_ne!(PtInRect(&bounds, target), 0);
        assert_ne!(WindowFromPoint(target), remote);
        hotkey(6);
        assert!(d.incoming_hidden());
        assert_eq!(d.surfaces(), (local, null_mut()));
        click(draw::INCOMING);
        assert!(!d.incoming_hidden());
        assert!(!d.surfaces().1.is_null());
        click(draw::UNDO);
        app.paint_ink();
        assert_eq!(d.surfaces(), (null_mut(), null_mut()));
        click(draw::REDO);
        app.paint_ink();
        assert!(!d.surfaces().0.is_null() && !d.surfaces().1.is_null());

        // Switch while drawing. The input moves immediately, and the two
        // copies never stack at identical coordinates in full monitor mode.
        hotkey(8);
        app.paint_ink();
        assert_eq!(d.activity.get(), Activity::Draw);
        assert_eq!(d.zone_mode.get(), ZoneMode::Monitor);
        let input = d.input.hwnd();
        GetWindowRect(input, &mut bounds);
        assert_eq!(
            [bounds.left, bounds.top, bounds.right, bounds.bottom],
            [0, 0, screen.right, screen.bottom]
        );
        assert!(d.surfaces().0.is_null() && !d.surfaces().1.is_null());
        hotkey(6);
        assert_eq!(d.surfaces(), (null_mut(), null_mut()));
        hotkey(6);
        click(draw::ERASE);
        app.paint_ink();
        assert_eq!(d.surfaces(), (null_mut(), null_mut()));
        SendMessageW(input, WM_LBUTTONDOWN, 1, xy(420, 320));
        SendMessageW(input, WM_LBUTTONUP, 0, xy(420, 320));
        app.paint_ink();
        GetWindowRect(d.surfaces().1, &mut bounds);
        let dot = POINT { x: 420, y: 320 };
        assert_ne!(PtInRect(&bounds, dot), 0);
        check_draw_panel(&app, dot);
        hotkey(7);
        assert_eq!(d.activity.get(), Activity::Select);
        let input = d.input.hwnd();
        SendMessageW(input, WM_LBUTTONDOWN, 1, xy(40, 40));
        SendMessageW(input, WM_LBUTTONUP, 0, xy(360, 220));
        assert_eq!(d.activity.get(), Activity::Draw);
        assert_eq!(d.zone_mode.get(), ZoneMode::Manual);
        GetWindowRect(d.input.hwnd(), &mut bounds);
        assert_eq!(
            [bounds.left, bounds.top, bounds.right, bounds.bottom],
            [40, 40, 360, 220]
        );
        hotkey(5);
        hotkey(7);
        SendMessageW(d.input.hwnd(), WM_KEYDOWN, VK_ESCAPE as usize, 0);
        assert_eq!(d.zone().unwrap().left, 40);
        click(draw::MONITOR);
        assert!(d.input.hwnd().is_null());
        assert_eq!(d.zone_mode.get(), ZoneMode::Monitor);
        hotkey(7);
        let input = d.input.hwnd();
        SendMessageW(input, WM_LBUTTONDOWN, 1, xy(50, 70));
        SendMessageW(input, WM_LBUTTONUP, 0, xy(370, 250));
        assert_eq!(d.activity.get(), Activity::Off);
        assert_eq!(d.zone_mode.get(), ZoneMode::Manual);
        click(draw::SOLO);
        assert!(!d.solo.get() && d.incoming_hidden());
        assert_eq!(d.surfaces(), (null_mut(), null_mut()));
        hotkey(6);
        d.brush.set(current);
        click(draw::BACK);
        assert!(!visible(draw::WIDTH) && visible(ui::DRAWING));
        if std::env::var_os("SIDEVIEW_UI_IMAGES").is_some() {
            SetWindowPos(
                hwnd,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            snapshot(hwnd, "editor");
            click(ui::DRAWING);
            snapshot(hwnd, "drawing");
            click(draw::FRIENDS);
            snapshot(hwnd, "friends");
            click(friends::BACK);
            click(draw::SOLO);
            snapshot(hwnd, "solo");
            click(draw::SOLO);
            click(draw::KEYS);
            snapshot(hwnd, "keybinds");
        }
        if app.hotkeys.draft.get().is_some() {
            click(ui::CANCEL_KEYS);
        }
        if !d.page.get() {
            click(ui::DRAWING);
        }
        click(draw::FRIENDS);
        for name in ["Alex", "Jamie"] {
            friends::remember(
                &app,
                profiles::Profile {
                    name: name.into(),
                    password: "local-test-only".into(),
                    secret: [1; 32],
                    peer: [2; 32],
                    relay: "https://example.org/".into(),
                },
            )
            .unwrap();
        }
        ui::refresh(&app);
        click(friends::PREV);
        click(friends::FORGET);
        assert_eq!(profiles::load(&sandbox).unwrap().len(), 2);
        click(friends::FORGET);
        let left = profiles::load(&sandbox).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name, "Jamie");
        DestroyWindow(hwnd);
        for filename in ["friends.dat", "drawing.txt"] {
            let file = sandbox.join(filename);
            if file.exists() {
                std::fs::remove_file(file).unwrap();
            }
        }
        std::fs::remove_dir(sandbox).unwrap();
    }
}

// Opt-in visual regression aid. Print only Sideview's own controls.
fn snapshot(hwnd: HWND, name: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrintWindow(hwnd: HWND, dc: HDC, flags: u32) -> i32;
    }
    unsafe {
        RedrawWindow(
            hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
        );
        DwmFlush();
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r);
        let (w, h) = (r.right, r.bottom);
        let dc = GetDC(hwnd);
        let mem = CreateCompatibleDC(dc);
        let image = CreateCompatibleBitmap(dc, w, h);
        let old = SelectObject(mem, image);
        for _ in 0..3 {
            assert_ne!(PrintWindow(hwnd, mem, 3), 0);
            GdiFlush();
            DwmFlush();
        }
        SelectObject(mem, old);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: 40,
                biWidth: w,
                biHeight: h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let size = 54 + (w * h * 4) as usize;
        let mut bmp = vec![0u8; size];
        bmp[..2].copy_from_slice(b"BM");
        bmp[2..6].copy_from_slice(&(size as u32).to_le_bytes());
        bmp[10] = 54;
        assert_eq!(
            GetDIBits(
                mem,
                image,
                0,
                h as u32,
                bmp[54..].as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS
            ),
            h
        );
        bmp[14..54].copy_from_slice(std::slice::from_raw_parts(
            (&raw const info.bmiHeader).cast::<u8>(),
            40,
        ));
        DeleteObject(image);
        DeleteDC(mem);
        ReleaseDC(hwnd, dc);
        fs::write(format!("target/{name}.bmp"), bmp).unwrap();
    }
}
