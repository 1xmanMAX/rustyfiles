//! PinDesk on the Home page: its quick actions (note, task, its windows), every task list as a card of its own in one row, with
//! its open tasks (a click ticks one off) and a line with the few chats touched last (a click opens one). No capture button: from here it
//! would only capture this window. Hidden with Settings › PinDesk › "PinDesk on Home" (`home_hidden` key
//! "pindesk").
//!
//! What is shown is read from PinDesk's own files on the background executor (`crate::pindesk::read_home`), again at most every
//! [`REREAD`] while Home is drawn; a change is asked of PinDesk (it writes its files itself) and shown at once here.

use super::*;
use crate::pindesk::HomeData;
use rf_core::pindesk as pd;

/// How old what Home shows of PinDesk may get before it is read again.
const REREAD: Duration = Duration::from_secs(20);

/// The open tasks a list's card shows before "+N more".
const CARD_TASKS: usize = 8;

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
            .child(action("pd-task", L::ListTodo, t!("Yeni görev")).on_click(cx.listener(|this, _, window, cx| this.pindesk_ask(true, window, cx))))
            .child(action("pd-note", L::NotebookPen, t!("Yeni not")).on_click(cx.listener(|this, _, window, cx| this.pindesk_ask(false, window, cx))))
            .child(action("pd-tasks", L::ListChecks, t!("Görevler")).on_click(|_, window, cx| crate::pindesk::send(pd::window("tareas"), window, cx)))
            .child(action("pd-gallery", L::Images, t!("Galeri")).on_click(|_, window, cx| crate::pindesk::send(pd::window("galeria"), window, cx)))
            .child(action("pd-drop", L::Inbox, t!("Bırakma kutusu")).on_click(|_, window, cx| crate::pindesk::send(pd::drop_box(), window, cx)))
            .child(action("pd-open", L::Pin, t!("PinDesk'i aç")).on_click(|_, window, cx| crate::pindesk::send(pd::main_window(), window, cx)));

        // every task list of every chat, one card each, side by side in a row that scrolls sideways when they do not fit: a
        // list never drops out because others are long; a long list shows its first tasks and "+N more"
        let card = || v_flex().flex_none().w(px(260.)).gap_1().p_3().rounded(theme::RADIUS).bg(p.tile_bg).border_1().border_color(p.border);
        let mut tasks = h_flex().id("pd-cards").gap_3().items_start().w_full().min_w_0().max_w(px(avail.max(240.))).overflow_x_scroll().pb_1();
        // The row turns the wheel sideways itself (GPUI's scroll for a row with only a sideways overflow), but the wheel went on to
        // the page as well: the page went down while the row went a little sideways, and the cards on the right could not be
        // reached (the user). When the cards are wider than the row, the wheel over them is the row's alone.
        let cards = data.lists.len().max(1) as f32;
        if cards * 260. + (cards - 1.) * 12. > avail.max(240.) {
            tasks = tasks.on_scroll(|_, _, cx| cx.stop_propagation());
        }
        if data.lists.is_empty() {
            tasks = tasks.child(card().child(div().text_sm().text_color(p.text_secondary).child(t!("Görev listesi yok"))));
        }
        for (g, list) in data.lists.iter().enumerate() {
            let head_title = if list.title.is_empty() { t!("Görev listesi").to_string() } else { list.title.clone() };
            let pr = list.project.clone();
            let done = list.total - list.open.len();
            let mut group = card().child(
                v_flex()
                    .id(("pd-g", g))
                    .px_1()
                    .pb_1()
                    .min_w_0()
                    .cursor_pointer()
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Sohbeti PinDesk'te aç")).build(w, cx))
                    .child(
                        h_flex()
                            .gap_1p5()
                            .min_w_0()
                            .child(Icon::new(L::ListChecks).size(px(14.)).text_color(p.accent))
                            .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(head_title))
                            .child(div().flex_none().text_xs().text_color(p.text_tertiary).child(format!("{done}/{}", list.total))),
                    )
                    .child(div().pl_5().min_w_0().truncate().text_xs().text_color(p.text_tertiary).child(list.project.name.clone()))
                    .on_click(move |_, window, cx| crate::pindesk::send(pd::open_project(&pr), window, cx)),
            );
            if list.open.is_empty() {
                group = group.child(
                    h_flex()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .text_sm()
                        .text_color(p.text_secondary)
                        .child(Icon::new(L::Check).size(px(14.)).text_color(p.accent))
                        .child(t!("Hepsi bitti")),
                );
            }
            for task in list.open.iter().take(CARD_TASKS) {
                let t = task.clone();
                group = group.child(
                    h_flex()
                        .id(SharedString::from(format!("pd-t-{}-{}-{}", task.project.id, task.list, task.index)))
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
                        .on_click(cx.listener(move |this, _, window, cx| {
                            crate::pindesk::send(pd::mark_task(&t, true), window, cx);
                            // shown at once; the next read brings what PinDesk wrote
                            if let Some(d) = this.pindesk_home.data.as_mut() {
                                if let Some(l) = d.lists.iter_mut().find(|l| l.list == t.list && l.project.id == t.project.id) {
                                    l.open.retain(|x| x.index != t.index);
                                }
                                d.open_tasks = d.open_tasks.saturating_sub(1);
                            }
                            this.pindesk_home.read_at = Some(Instant::now());
                            cx.notify();
                        })),
                );
            }
            let more = list.open.len().saturating_sub(CARD_TASKS);
            if more > 0 {
                let pr = list.project.clone();
                group = group.child(
                    div()
                        .id(("pd-more", g))
                        .px_2()
                        .pt_1()
                        .text_xs()
                        .text_color(p.accent)
                        .cursor_pointer()
                        .child(format!("+{more} {}", t!("görev daha")))
                        .on_click(move |_, window, cx| crate::pindesk::send(pd::open_project(&pr), window, cx)),
                );
            }
            tasks = tasks.child(group);
        }
        let tasks_card = v_flex()
            .gap_2()
            .min_w_0()
            .child(div().text_xs().text_color(p.text_secondary).child(format!("{} · {} ({})", t!("Görev listeleri"), t!("Açık görevler"), data.open_tasks)))
            .child(tasks);

        // the pin groups saved in PinDesk (Ctrl+G there): a click only opens PinDesk (no request to open one group is known)
        let mut pin_groups = h_flex().flex_wrap().gap_1p5().items_center().max_w(px(900.));
        if !data.pin_groups.is_empty() {
            pin_groups = pin_groups.child(div().text_xs().text_color(p.text_tertiary).mr_1().child(t!("Pin grupları")));
        }
        for (i, g) in data.pin_groups.iter().enumerate() {
            pin_groups = pin_groups.child(
                h_flex()
                    .id(("pd-pg", i))
                    .gap_1p5()
                    .px_2()
                    .py_0p5()
                    .max_w(px(240.))
                    .rounded(theme::RADIUS_SM)
                    .border_1()
                    .border_color(if g.current { p.accent } else { p.border })
                    .bg(p.tile_bg)
                    .text_xs()
                    .text_color(p.text)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.tile_hover))
                    .child(Icon::new(L::Pin).size(px(12.)).text_color(p.accent))
                    .child(div().min_w_0().truncate().child(g.name.clone()))
                    .child(div().flex_none().text_color(p.text_tertiary).child(format!("{} {}", g.pins, t!("pin"))))
                    .on_click(|_, window, cx| crate::pindesk::send(pd::main_window(), window, cx)),
            );
        }

        // the few chats touched last, as one line of small links (the full list is PinDesk's own)
        let mut chats = h_flex().flex_wrap().gap_1p5().items_center().max_w(px(900.));
        if !data.projects.is_empty() {
            chats = chats.child(div().text_xs().text_color(p.text_tertiary).mr_1().child(t!("Son sohbetler")));
        }
        for (i, project) in data.projects.iter().enumerate() {
            let pr = project.clone();
            chats = chats.child(
                h_flex()
                    .id(("pd-c", i))
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .max_w(px(200.))
                    .rounded(theme::RADIUS_SM)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover).text_color(p.text))
                    .child(Icon::new(L::MessageSquare).size(px(12.)).text_color(p.accent))
                    .child(div().min_w_0().truncate().child(project.name.clone()))
                    .on_click(move |_, window, cx| crate::pindesk::send(pd::open_project(&pr), window, cx)),
            );
        }
        let body = v_flex().gap_3().child(tasks_card).child(pin_groups).child(chats).into_any_element();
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
