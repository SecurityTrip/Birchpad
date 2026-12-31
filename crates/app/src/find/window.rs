//! The find panel in a window of its own (Preferences > Searching > The find panel floats in a
//! window of its own, ADR 0070).
//!
//! A field of GPUI's belongs to the window it was made in (its focus, its caret's blinking), so
//! the panel is made again in the window it goes to, with what it held. The window answers no
//! command itself: what its keys ask for (F3, Escape) goes on to the main window, whose
//! workspace answers the panel's events as it does for the docked one.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, Global,
    Pixels, Size, TitlebarOptions, WeakEntity, Window, WindowBounds, WindowKind, WindowOptions,
    div, point, prelude::*, px, size,
};

use crate::commands::RunCommand;
use crate::find::{FindBar, FindTab};
use crate::workspace::Workspace;

/// The size the window opens at: the panel with its buttons in a column at the right.
const SIZE: (f32, f32) = (810., 370.);

/// The root of the find panel's window.
pub struct FindWindow {
    pub bar: Entity<FindBar>,
    /// The window of the workspace whose panel this is.
    main: AnyWindowHandle,
    focus_handle: FocusHandle,
}

impl FindWindow {
    fn new(
        bar: Entity<FindBar>,
        main: AnyWindowHandle,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The window's close button: the panel is closed, as its own Close button closes it.
        window.on_window_should_close(cx, move |window, cx| {
            workspace
                .update(cx, |workspace, cx| {
                    if workspace.find_window_handle == Some(window.window_handle()) {
                        workspace.find_window_closed(cx);
                    }
                })
                .ok();
            true
        });
        Self {
            bar,
            main,
            focus_handle: cx.focus_handle(),
        }
    }

    /// A command of a key pressed here, for the main window: its workspace runs the commands.
    fn forward(&mut self, command: &RunCommand, _: &mut Window, cx: &mut Context<Self>) {
        let (command, main) = (command.clone(), self.main);
        cx.defer(move |cx| {
            main.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(command), cx);
            })
            .ok();
        });
    }
}

impl Focusable for FindWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FindWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = div()
            .id("find-window")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::forward))
            .size_full()
            .bg(crate::theme::paint(crate::theme::ui().surface))
            .text_color(crate::theme::paint(crate::theme::ui().text));
        if crate::workbench::enabled(cx) {
            frame.p(px(crate::workbench::INSET)).child(
                crate::workbench::surface()
                    .id("workbench-floating-find")
                    .debug_selector(|| "workbench-floating-find".into())
                    .child(self.bar.clone()),
            )
        } else {
            frame.child(self.bar.clone())
        }
    }
}

/// The find windows open, so that closing the last main window still quits.
#[derive(Default)]
struct FindWindows(HashSet<AnyWindowHandle>);

impl Global for FindWindows {}

/// Whether `window` is a find panel's window.
pub fn is_find_window(window: AnyWindowHandle, cx: &App) -> bool {
    cx.try_global::<FindWindows>()
        .is_some_and(|windows| windows.0.contains(&window))
}

/// Where the window opens: near the top right corner of the main window, over its documents.
pub fn placement(main: Bounds<Pixels>) -> Bounds<Pixels> {
    let (width, height) = (px(SIZE.0), px(SIZE.1));
    let x = (main.right() - width - px(32.)).max(main.left());
    let y = main.top() + px(96.);
    Bounds::new(point(x, y), size(width, height))
}

/// Fit both the initial bounds and the native resize limit to the owner's display.
pub fn fit_to_display(
    mut bounds: Bounds<Pixels>,
    area: Option<Bounds<Pixels>>,
) -> (Bounds<Pixels>, Size<Pixels>) {
    if let Some(area) = area.filter(|area| !area.is_empty()) {
        bounds.size = bounds.size.min(&area.size);
        let last = area.bottom_right() - point(bounds.size.width, bounds.size.height);
        bounds.origin = bounds.origin.clamp(&area.origin, &last);
    }
    // GPUI keeps this limit for the window's lifetime. Allow the compact layout
    // even when Find opens on a wide display and later moves to a narrower one.
    let minimum = size(px(360.), px(230.)).min(&bounds.size);
    (bounds, minimum)
}

/// The latest request for a floating Find window, even while the platform is opening it.
pub(crate) enum FindIntent {
    Show {
        tab: FindTab,
        text: Option<String>,
        in_selection: Option<bool>,
    },
    Focus,
}

pub(crate) struct PendingFindWindow {
    token: Rc<()>,
    intent: FindIntent,
}

impl PendingFindWindow {
    fn request(&mut self, intent: FindIntent) {
        // A request to focus an existing window does not change its active tab or query.
        if matches!(intent, FindIntent::Show { .. }) {
            self.intent = intent;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_does_not_discard_the_queued_tab_or_query() {
        let mut pending = PendingFindWindow {
            token: Rc::new(()),
            intent: FindIntent::Focus,
        };
        pending.request(FindIntent::Show {
            tab: FindTab::Replace,
            text: Some("selected text".to_owned()),
            in_selection: Some(true),
        });
        pending.request(FindIntent::Focus);
        assert!(matches!(
            pending.intent,
            FindIntent::Show {
                tab: FindTab::Replace,
                text: Some(ref text),
                in_selection: Some(true),
            } if text == "selected text"
        ));
    }
}

impl Workspace {
    /// The find panel's window, while it is open.
    pub fn find_panel_window(&self) -> Option<AnyWindowHandle> {
        self.find_window_handle
    }

    /// Reuse an open window or start one asynchronous open. While it opens, the latest
    /// command wins, and closing or docking the panel invalidates the pending request.
    pub(crate) fn find_window(
        &mut self,
        intent: FindIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.find_window_handle
            && cx.windows().contains(&open)
        {
            self.show_find_window(open, intent, window, cx);
            return;
        }
        if let Some(pending) = &mut self.pending_find_window {
            pending.request(intent);
            return;
        }
        let token = Rc::new(());
        self.pending_find_window = Some(PendingFindWindow {
            token: token.clone(),
            intent,
        });
        let contents = self.find_bar.read(cx).contents(cx);
        let main = window.window_handle();
        let owner = native::handle(window);
        let workspace = cx.entity().downgrade();
        let display = window.display(cx);
        let (bounds, minimum) = fit_to_display(
            placement(window.bounds()),
            display.as_ref().map(|display| display.visible_bounds()),
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id: display.map(|display| display.id()),
            titlebar: Some(TitlebarOptions {
                title: Some(t!("find.find").into()),
                ..TitlebarOptions::default()
            }),
            kind: WindowKind::Floating,
            window_min_size: Some(minimum),
            is_minimizable: false,
            app_id: Some(crate::APP_ID.to_owned()),
            ..WindowOptions::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |find, cx| {
            if let Some(owner) = owner.filter(|_| cx.windows().contains(&main)) {
                native::keep_above(find, owner);
            }
            cx.default_global::<FindWindows>()
                .0
                .insert(find.window_handle());
            // The folder context menu may fill in the old panel after requesting this
            // window. Read its fields when the builder runs, not when scheduling it.
            let contents = workspace.upgrade().map_or(contents, |workspace| {
                workspace.read(cx).find_bar.read(cx).contents(cx)
            });
            let bar = cx.new(|cx| FindBar::with_contents(contents, find, cx));
            cx.new(|cx| FindWindow::new(bar, main, workspace, find, cx))
        });
        cx.spawn(async move |workspace, cx| {
            let opened = opened.await;
            cx.update(move |cx| {
                let mut orphan = opened.as_ref().ok().map(|(handle, _)| *handle);
                main.update(cx, |_, window, cx| {
                    workspace
                        .update(cx, |workspace, cx| {
                            let Some(pending) = workspace
                                .pending_find_window
                                .take_if(|pending| Rc::ptr_eq(&pending.token, &token))
                            else {
                                return;
                            };
                            match opened {
                                Ok((handle, find_window)) if cx.windows().contains(&handle) => {
                                    orphan = None;
                                    let bar = find_window.read(cx).bar.clone();
                                    workspace.set_find_bar(bar, window, cx);
                                    workspace.find_window_handle = Some(handle);
                                    workspace.show_find_window(handle, pending.intent, window, cx);
                                }
                                Ok(_) => {}
                                Err(error) => {
                                    workspace.report(Some(format!("{error:#}")), true, cx);
                                }
                            }
                        })
                        .ok();
                })
                .ok();
                if let Some(handle) = orphan {
                    cx.default_global::<FindWindows>().0.remove(&handle);
                    handle
                        .update(cx, |_, window, _| window.remove_window())
                        .ok();
                }
            });
        })
        .detach();
    }

    /// The panel the workspace answers from now on.
    fn set_find_bar(&mut self, bar: Entity<FindBar>, window: &mut Window, cx: &mut Context<Self>) {
        self.find_events = cx.subscribe_in(&bar, window, Self::on_find_bar_event);
        for log in self.logs.values() {
            log.update(cx, |log, cx| {
                log.bar = bar.clone();
                cx.notify();
            });
        }
        self.find_bar = bar;
    }

    /// Shows the requested tab and focuses the live floating window.
    fn show_find_window(
        &mut self,
        handle: AnyWindowHandle,
        intent: FindIntent,
        main: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let apply_directory_default = matches!(intent, FindIntent::Show { .. });
        let bar = self.find_bar.clone();
        handle
            .update(cx, move |_, window, cx| {
                window.activate_window();
                bar.update(cx, |bar, cx| match intent {
                    FindIntent::Show {
                        tab,
                        text,
                        in_selection,
                    } => {
                        bar.show(tab, text, in_selection, window, cx);
                    }
                    FindIntent::Focus => bar.focus_find_field(window, cx),
                });
            })
            .ok();
        if apply_directory_default {
            self.follow_current_document(main, cx);
        }
        cx.notify();
    }

    /// The panel's window was closed by its close button: the panel is closed.
    pub(crate) fn find_window_closed(&mut self, cx: &mut Context<Self>) {
        if let Some(handle) = self.find_window_handle.take() {
            cx.default_global::<FindWindows>().0.remove(&handle);
        }
        self.find_bar.update(cx, |bar, cx| {
            bar.visible = false;
            cx.notify();
        });
        cx.notify();
    }

    /// Closes the panel's window, if it is open.
    pub(crate) fn close_find_window(&mut self, cx: &mut Context<Self>) {
        self.pending_find_window = None;
        let Some(handle) = self.find_window_handle else {
            return;
        };
        self.find_window_closed(cx);
        // After the event that asked for it: the window may be the one handling it.
        cx.defer(move |cx| {
            handle
                .update(cx, |_, window, _| window.remove_window())
                .ok();
        });
    }

    /// The panel's button: the docked panel goes into a window of its own, the panel in its
    /// window docks under the documents. Kept in the settings, as Preferences keeps it.
    pub fn toggle_find_floating(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let floats = !FindBar::floats(cx);
        let value = toml::Value::Boolean(floats);
        if let Err(error) = crate::preferences::set("searching.find-panel-floats", Some(value), cx)
        {
            self.report(Some(error.to_string()), true, cx);
            return;
        }
        if floats {
            self.find_window(FindIntent::Focus, window, cx);
        } else {
            let contents = self.find_bar.read(cx).contents(cx);
            self.close_find_window(cx);
            let bar = cx.new(|cx| FindBar::with_contents(contents, window, cx));
            bar.update(cx, |bar, cx| {
                bar.visible = true;
                bar.focus_find_field(window, cx);
            });
            self.set_find_bar(bar, window, cx);
            window.activate_window();
        }
        cx.notify();
    }
}

/// The panel's window kept above the main window, as a window it owns: Windows has owned
/// windows, which GPUI does not make (its `Floating` is a window like any other there).
mod native {
    use gpui_kit::Window;
    use raw_window_handle::RawWindowHandle;

    /// The main window's handle, for [`keep_above`]; none in the tests, which have no system
    /// windows.
    pub(super) fn handle(window: &Window) -> Option<RawWindowHandle> {
        if cfg!(feature = "test-support") {
            return None;
        }
        raw_window_handle::HasWindowHandle::window_handle(window)
            .ok()
            .map(|handle| handle.as_raw())
    }

    #[cfg(windows)]
    pub(super) fn keep_above(find: &Window, owner: RawWindowHandle) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GWLP_HWNDPARENT, SetWindowLongPtrW};
        let Ok(find) = raw_window_handle::HasWindowHandle::window_handle(find) else {
            return;
        };
        let (RawWindowHandle::Win32(find), RawWindowHandle::Win32(owner)) = (find.as_raw(), owner)
        else {
            return;
        };
        // SAFETY: both handles are live windows of this process, given by GPUI; setting the
        // owner only makes the find window stay above the main one and close with it.
        #[allow(unsafe_code)]
        unsafe {
            SetWindowLongPtrW(find.hwnd.get() as _, GWLP_HWNDPARENT, owner.hwnd.get() as _);
        }
    }

    /// macOS: GPUI's `Floating` is a floating window's level; X11 and Wayland: a window
    /// transient for, or a child of, the active one.
    #[cfg(not(windows))]
    pub(super) fn keep_above(_: &Window, _: RawWindowHandle) {}
}
