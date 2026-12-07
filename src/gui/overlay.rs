use gpui::{
    App, Bounds, Context, FontWeight, Window, WindowBounds, WindowHandle, WindowKind,
    WindowOptions, div, prelude::*, px, rgb, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, HWND_TOPMOST, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW,
};

use super::lightcraft::{Display, Feedback, MenuKind};
use super::{ACCENT, ACCENT_BG, LINE, MUTED, PANEL, TEXT, col, row};

#[derive(Default)]
pub(super) struct Overlay {
    window: Option<WindowHandle<DialView>>,
    current: Option<Feedback>,
}

impl Overlay {
    pub(super) fn sync(&mut self, feedback: Option<&Feedback>, cx: &mut App) -> anyhow::Result<()> {
        if self.current.as_ref() == feedback {
            return Ok(());
        }
        if let Some(feedback) = feedback {
            let handle = if let Some(handle) = self.window {
                handle
            } else {
                let bounds = Bounds::centered(None, size(px(294.), px(105.)), cx);
                let data = feedback.clone();
                let handle = cx.open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        titlebar: None,
                        focus: false,
                        show: false,
                        kind: WindowKind::PopUp,
                        is_movable: false,
                        is_resizable: false,
                        is_minimizable: false,
                        ..Default::default()
                    },
                    move |_, cx| cx.new(|_| DialView(data)),
                )?;
                self.window = Some(handle);
                handle
            };
            handle.update(cx, |view, window, cx| {
                view.0 = feedback.clone();
                cx.notify();
                if let Some(hwnd) = native_handle(window) {
                    place(hwnd, feedback);
                }
            })?;
        } else if let Some(handle) = self.window {
            handle.update(cx, |_, window, _| {
                if let Some(hwnd) = native_handle(window) {
                    unsafe { ShowWindow(hwnd, SW_HIDE) };
                }
            })?;
        }
        self.current = feedback.cloned();
        Ok(())
    }
}

struct DialView(Feedback);

const VISIBLE_OPTIONS: usize = 6;

impl Render for DialView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let layout = col()
            .size_full()
            .bg(rgb(PANEL))
            .text_color(rgb(TEXT))
            .border_1()
            .border_color(rgb(LINE))
            .p_3()
            .gap_2();
        match &self.0.display {
            Display::Menu {
                kind,
                items,
                index,
                active,
            } => {
                let (title, confirm) = match kind {
                    MenuKind::Profiles => {
                        ("LightCraft profiles", "JOG to select   ·   ESC to cancel")
                    }
                    MenuKind::Dial => {
                        ("LightCraft dial", "STOP/PLAY to select   ·   ESC to cancel")
                    }
                };
                let first = index
                    .saturating_sub(VISIBLE_OPTIONS / 2)
                    .min(items.len().saturating_sub(VISIBLE_OPTIONS));
                layout
                    .child(
                        row()
                            .justify_between()
                            .text_sm()
                            .child(div().font_weight(FontWeight::BOLD).child(title))
                            .child(
                                div()
                                    .text_color(rgb(ACCENT))
                                    .truncate()
                                    .child(self.0.profile.clone()),
                            ),
                    )
                    .children(
                        items
                            .iter()
                            .enumerate()
                            .skip(first)
                            .take(VISIBLE_OPTIONS)
                            .map(|(i, label)| {
                                let selected = i == *index;
                                row()
                                    .justify_between()
                                    .rounded_md()
                                    .px_2()
                                    .py_1()
                                    .text_sm()
                                    .bg(rgb(if selected { ACCENT_BG } else { PANEL }))
                                    .text_color(rgb(if selected { ACCENT } else { TEXT }))
                                    .child(div().min_w_0().truncate().child(label.clone()))
                                    .when(i == *active, |row| {
                                        row.child(
                                            div().text_xs().text_color(rgb(MUTED)).child("Active"),
                                        )
                                    })
                            }),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(confirm))
            }
            Display::Value { label, value } => layout
                .child(div().text_sm().text_color(rgb(MUTED)).child(*label))
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(ACCENT))
                        .truncate()
                        .child(value.clone()),
                ),
        }
    }
}

fn native_handle(window: &Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

fn place(hwnd: HWND, feedback: &Feedback) {
    let owner = feedback.window as HWND;
    if owner != unsafe { GetForegroundWindow() } {
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        return;
    }
    let mut region = RECT::default();
    let monitor = unsafe { MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST) };
    let mut work_area = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetWindowRect(owner, &mut region) } == 0
        || unsafe { GetMonitorInfoW(monitor, &mut work_area) } == 0
    {
        unsafe { ShowWindow(hwnd, SW_HIDE) };
        return;
    }
    let scale = unsafe { GetDpiForWindow(owner) }.max(96) as f64 / 96.;
    let px = |value: f64| (value * scale).round() as i32;
    let width = px(294.);
    let height = match &feedback.display {
        Display::Menu { items, .. } => px(90. + 35. * items.len().min(VISIBLE_OPTIONS) as f64),
        Display::Value { .. } => px(90.),
    };
    let bounds = work_area.rcWork;
    let left = (region.right - width - px(30.))
        .clamp(bounds.left, (bounds.right - width).max(bounds.left));
    let top = (region.bottom - height - px(58.))
        .clamp(bounds.top, (bounds.bottom - height).max(bounds.top));
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(
            hwnd,
            GWL_EXSTYLE,
            style | (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) as isize,
        );
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            left,
            top,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    use anyhow::{Context as _, ensure};
    use gpui::Application;
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible;

    use super::*;

    #[test]
    #[ignore = "requires an interactive Windows session"]
    fn hud_shows_without_activating_and_hides_when_cleared() {
        let result = Rc::new(RefCell::new(None));
        let observed = Rc::clone(&result);
        Application::new().run(move |cx: &mut App| {
            let timer = cx.background_executor().clone();
            cx.spawn(async move |cx| {
                let mut overlay = Overlay::default();
                let started = cx.update(|cx| -> anyhow::Result<_> {
                    let owner = unsafe { GetForegroundWindow() };
                    ensure!(!owner.is_null(), "a foreground window is required");
                    overlay.sync(
                        Some(&Feedback {
                            window: owner as isize,
                            profile: "Develop".into(),
                            display: Display::Menu {
                                kind: MenuKind::Profiles,
                                items: vec!["Cull".into(), "Develop".into()],
                                index: 0,
                                active: 1,
                            },
                        }),
                        cx,
                    )?;
                    ensure!(
                        unsafe { GetForegroundWindow() } == owner,
                        "the dial overlay took focus"
                    );
                    let handle = overlay.window.context("dial overlay window")?;
                    let hwnd = handle
                        .update(cx, |_, window, _| native_handle(window))?
                        .context("native dial overlay handle")?;
                    ensure!(
                        unsafe { IsWindowVisible(hwnd) } != 0,
                        "the dial overlay is hidden"
                    );
                    Ok(hwnd)
                });
                timer.timer(Duration::from_millis(160)).await;
                let finished = started.and_then(|started| started).and_then(|hwnd| {
                    cx.update(|cx| -> anyhow::Result<()> {
                        overlay.sync(None, cx)?;
                        ensure!(
                            unsafe { IsWindowVisible(hwnd) } == 0,
                            "the dial overlay did not hide"
                        );
                        Ok(())
                    })?
                });
                *observed.borrow_mut() = Some(finished);
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
        result
            .borrow_mut()
            .take()
            .expect("overlay test did not finish")
            .unwrap();
    }
}
