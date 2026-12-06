//! PinDesk on the Home page: its quick actions (capture, note, task, its windows), the open tasks of every list (a click ticks one
//! off) and the chats touched last (a click opens one). Hidden with Settings › PinDesk › "PinDesk on Home" (`home_hidden` key
//! "pindesk").
//!
//! What is shown is read from PinDesk's own files on the background executor (`crate::pindesk::read_home`), again at most every
//! [`REREAD`] while Home is drawn; a change is asked of PinDesk (it writes its files itself) and shown at once here.

use super::*;
use crate::pindesk::HomeData;
use rf_core::pindesk as pd;

/// How old what Home shows of PinDesk may get before it is read again.
const REREAD: Duration = Duration::from_secs(20);

/// What a folder view keeps of PinDesk for its Home page.
#[derive(Default)]
pub(super) struct PinDeskHome {
    data: Option<HomeData>,
    reading: bool,
    read_at: Option<Instant>,
}

impl FolderView {
    /// Starts a read of PinDesk's data when what Home shows is missing or old.
    fn pindesk_home_refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        let h = &mut self.pindesk_home;
        if h.reading || (!force && h.read_at.is_some_and(|t| t.elapsed() < REREAD)) {
            return;
        }
        h.reading = true;
        let task = cx.background_executor().spawn(async move { crate::pindesk::read_home() });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            let _ = this.update(cx, |v, cx| {
                v.pindesk_home = PinDeskHome { data: Some(data), reading: false, read_at: Some(Instant::now()) };
                cx.notify();
            });
        })
        .detach();
    }

    /// The section, or nothing while the first read is under way.
    pub(super) fn render_pindesk_home(&mut self, p: &Palette, avail: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.pindesk_home_refresh(false, cx);
        let data = self.pindesk_home.data.clone()?;
        let p = *p;
        let section = div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("PinDesk");
        // a pill button of the action row
        let action = |id: &'static str, icon: L, label: &'static str| {
            h_flex()
                .id(id)
                .gap_1p5()
                .px_3()
                .py_1()
                .rounded(theme::RADIUS_SM)
                .bg(p.tile_bg)
                .border_1()
                .border_color(p.border)
                .text_sm()
                .text_color(p.text)
                .cursor_pointer()
                .hover(|s| s.bg(p.tile_hover))
                .child(Icon::new(icon).size(px(14.)).text_color(p.accent))
                .child(label)
        };
        if !data.installed {
            return Some(
                v_flex()
                    .gap_2()
                    .child(section)
                    .child(
                        div()
                            .max_w(px(900.))
                            .text_sm()
                            .text_color(p.text_secondary)
                            .child(t!("PinDesk kurulu değil. Kurulduğunda Boşluk dosyaları onda gösterir; görevleriniz ve sohbetleriniz burada durur.")),
                    )
                    .into_any_element(),
            );
        }
        let actions = h_flex()
            .flex_wrap()
            .gap_2()
            .child(action("pd-capture", L::Crop, t!("Yakala")).on_click(|_, window, cx| crate::pindesk::send(pd::capture(), window, cx)))
            .child(action("pd-task", L::ListTodo, t!("Yeni görev")).on_click(cx.listener(|this, _, window, cx| this.pindesk_ask(true, window, cx))))
            .child(action("pd-note", L::NotebookPen, t!("Yeni not")).on_click(cx.listener(|this, _, window, cx| this.pindesk_ask(false, window, cx))))
            .child(action("pd-tasks", L::ListChecks, t!("Görevler")).on_click(|_, window, cx| crate::pindesk::send(pd::window("tareas"), window, cx)))
            .child(action("pd-gallery", L::Images, t!("Galeri")).on_click(|_, window, cx| crate::pindesk::send(pd::window("galeria"), window, cx)))
            .child(action("pd-drop", L::Inbox, t!("Bırakma kutusu")).on_click(|_, window, cx| crate::pindesk::send(pd::drop_box(), window, cx)))
            .child(action("pd-open", L::Pin, t!("PinDesk'i aç")).on_click(|_, window, cx| crate::pindesk::send(pd::main_window(), window, cx)));

        // the open tasks: a row each, the box ticks it off in PinDesk
        let mut tasks = v_flex().gap_0p5().min_w_0();
        if data.tasks.is_empty() {
            tasks = tasks.child(div().px_2().py_1().text_sm().text_color(p.text_secondary).child(t!("Açık görev yok")));
        }
        for (i, task) in data.tasks.iter().enumerate() {
            let where_ = if task.list_title.is_empty() { task.project.name.clone() } else { format!("{} · {}", task.project.name, task.list_title) };
            let t = task.clone();
            tasks = tasks.child(
                h_flex()
                    .id(("pd-t", i))
                    .gap_2()
                    .px_2()
                    .py_1()
                    .min_w_0()
                    .rounded(theme::RADIUS_SM)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Bitti olarak işaretle")).build(w, cx))
                    .child(div().flex_none().size(px(14.)).rounded(px(3.)).border_1().border_color(p.text_secondary))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.text).child(task.text.clone()))
                    .child(div().flex_none().max_w(px(200.)).truncate().text_xs().text_color(p.text_tertiary).child(where_))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        crate::pindesk::send(pd::mark_task(&t, true), window, cx);
                        // shown at once; the next read brings what PinDesk wrote
                        if let Some(d) = this.pindesk_home.data.as_mut() {
                            d.tasks.retain(|x| !(x.list == t.list && x.index == t.index && x.project.id == t.project.id));
                            d.open_tasks = d.open_tasks.saturating_sub(1);
                        }
                        this.pindesk_home.read_at = Some(Instant::now());
                        cx.notify();
                    })),
            );
        }
        let more = data.open_tasks.saturating_sub(data.tasks.len());
        if more > 0 {
            tasks = tasks.child(
                div()
                    .id("pd-more")
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(p.accent)
                    .cursor_pointer()
                    .child(format!("+{more} {}", t!("görev daha")))
                    .on_click(|_, window, cx| crate::pindesk::send(pd::window("tareas"), window, cx)),
            );
        }
        let tasks_card = v_flex()
            .gap_1()
            .p_3()
            .min_w_0()
            .rounded(theme::RADIUS)
            .bg(p.tile_bg)
            .border_1()
            .border_color(p.border)
            .child(div().text_xs().text_color(p.text_secondary).child(format!("{} ({})", t!("Açık görevler"), data.open_tasks)))
            .child(tasks);

        // the chats touched last
        let mut chats = div().grid().grid_cols(tile_cols((avail - 12.) / 2., 140., 220., 8.).max(1)).gap_2();
        for (i, project) in data.projects.iter().enumerate() {
            let pr = project.clone();
            chats = chats.child(
                h_flex()
                    .id(("pd-c", i))
                    .gap_2()
                    .p_2()
                    .min_w_0()
                    .rounded(theme::RADIUS_SM)
                    .bg(p.tile_bg)
                    .border_1()
                    .border_color(p.border)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.tile_hover))
                    .child(Icon::new(L::MessageSquare).size(px(16.)).text_color(p.accent))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.text).child(project.name.clone()))
                    .on_click(move |_, window, cx| crate::pindesk::send(pd::open_project(&pr), window, cx)),
            );
        }
        let wide = avail >= 760.;
        let body = if wide {
            h_flex().items_start().gap_3().child(div().flex_1().min_w_0().child(tasks_card)).child(div().flex_1().min_w_0().child(chats)).into_any_element()
        } else {
            v_flex().gap_3().child(tasks_card).child(chats).into_any_element()
        };
        Some(
            v_flex()
                .gap_3()
                .child(
                    h_flex().max_w(px(900.)).justify_between().items_center().child(section).child(
                        div()
                            .id("pd-reload")
                            .px_2()
                            .py_0p5()
                            .rounded(theme::RADIUS_SM)
                            .text_xs()
                            .text_color(p.text_secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover).text_color(p.text))
                            .child(t!("Yenile"))
                            .on_click(cx.listener(|this, _, _, cx| this.pindesk_home_refresh(true, cx))),
                    ),
                )
                .child(actions)
                .child(body)
                .into_any_element(),
        )
    }

    /// "New task" / "New note" from Home: PinDesk writes it down, and Home reads PinDesk again a moment later.
    fn pindesk_ask(&mut self, task: bool, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity().downgrade();
        crate::pindesk::ask_then(
            task,
            move |cx| {
                let me = me.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(800)).await;
                    let _ = me.update(cx, |v, cx| v.pindesk_home_refresh(true, cx));
                })
                .detach();
            },
            window,
            cx,
        );
    }
}
