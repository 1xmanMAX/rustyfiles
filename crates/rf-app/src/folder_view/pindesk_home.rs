//! PinDesk on the Home page: its quick actions (note, task, its windows), every task list as a card of its own in one row, with
//! its open tasks (a click ticks one off; each shows its subtasks beneath it, in as far as their level, with "x/y", and "+" writes
//! down a new subtask inside it) and a line with the few chats touched last (a click opens one). No capture button: from here it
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

/// The subtasks a task shows in its card before "+N subtasks"; the rest are in PinDesk.
const CARD_SUBS: usize = 6;

/// How far in a subtask goes in its card, a level.
const SUB_INDENT: f32 = 16.;

/// What a folder view keeps of PinDesk for its Home page.
#[derive(Default)]
pub(super) struct PinDeskHome {
    data: Option<HomeData>,
    reading: bool,
    read_at: Option<Instant>,
    /// A subtask was asked of PinDesk and not read back yet. Until then the lines' numbers shown here may be old (a subtask
    /// moves every line below it down one), so a tick would land on the wrong line: clicks wait for the next read.
    adding: bool,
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
                v.pindesk_home = PinDeskHome { data: Some(data), reading: false, read_at: Some(Instant::now()), adding: false };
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
            for open in list.open.iter().take(CARD_TASKS) {
                let progress = open.progress();
                group = group.child(self.pindesk_task_row(&open.task, (progress.1 > 0).then_some(progress), &p, cx));
                for sub in open.subs.iter().take(CARD_SUBS) {
                    group = group.child(self.pindesk_task_row(sub, None, &p, cx));
                }
                let more = open.subs.len().saturating_sub(CARD_SUBS);
                if more > 0 {
                    let pr = list.project.clone();
                    group = group.child(
                        div()
                            .id(SharedString::from(format!("pd-sm-{}-{}-{}", open.task.project.id, open.task.list, open.task.index)))
                            .pl(px(SUB_INDENT + 8.))
                            .text_xs()
                            .text_color(p.accent)
                            .cursor_pointer()
                            .child(format!("+{more} {}", t!("alt görev daha")))
                            .on_click(move |_, window, cx| crate::pindesk::send(pd::open_project(&pr), window, cx)),
                    );
                }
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

    /// A line of a list's card: a task of the list (with its subtasks' "x/y") or a subtask, in as far as its level. A click ticks
    /// it off (a done subtask: back on); "+" writes down a subtask inside it, as PinDesk's task window does (subtasks, 6-dec-2026).
    fn pindesk_task_row(&self, task: &pd::Task, progress: Option<(usize, usize)>, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let p = *p;
        let id = format!("pd-t-{}-{}-{}", task.project.id, task.list, task.index);
        let row_group = SharedString::from(id.clone());
        let check = div().flex_none().size(px(14.)).rounded(px(3.)).border_1().flex().items_center().justify_center();
        let check = if task.done {
            check.border_color(p.accent).bg(p.accent).child(Icon::new(L::Check).size(px(10.)).text_color(p.accent_text))
        } else {
            check.border_color(p.text_secondary)
        };
        let text = div().flex_1().min_w_0().truncate().text_color(if task.done { p.text_tertiary } else { p.text }).child(task.text.clone());
        let text = if task.done { text.line_through() } else { text };
        let tip = SharedString::from(if task.done { t!("Yapılmadı olarak işaretle").to_string() } else { t!("Bitti olarak işaretle").to_string() });
        let mut row = h_flex()
            .id(SharedString::from(id.clone()))
            .group(row_group.clone())
            .gap_2()
            .pl(px(8. + f32::from(task.level) * SUB_INDENT))
            .pr_1()
            .py(px(if task.level == 0 { 4. } else { 2. }))
            .min_w_0()
            .rounded(theme::RADIUS_SM)
            .cursor_pointer()
            .hover(|s| s.bg(p.hover))
            .when(task.level == 0, |d| d.text_sm())
            .when(task.level > 0, |d| d.text_xs())
            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
            .child(check)
            .child(text);
        if let Some((done, of)) = progress {
            row = row.child(div().flex_none().text_xs().text_color(if done == of { p.accent } else { p.text_tertiary }).child(format!("{done}/{of}")));
        }
        // deeper than PinDesk's last level there is no "+"
        if task.level < pd::MAX_LEVEL {
            let parent = task.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-add")))
                    .flex_none()
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .opacity(0.35)
                    .group_hover(row_group, |s| s.opacity(1.0))
                    .hover(|s| s.bg(p.tile_hover))
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Alt görev ekle")).build(w, cx))
                    .child(Icon::new(L::Plus).size(px(12.)).text_color(p.accent))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.pindesk_ask_subtask(parent.clone(), window, cx);
                    })),
            );
        }
        let t = task.clone();
        row.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            if this.pindesk_home.adding {
                // the numbers may be old: read again first (see `adding`)
                this.pindesk_home_refresh(true, cx);
                return;
            }
            let done = !t.done;
            crate::pindesk::send(pd::mark_task(&t, done), window, cx);
            // shown at once; the next read brings what PinDesk wrote
            if let Some(d) = this.pindesk_home.data.as_mut() {
                if let Some(l) = d.lists.iter_mut().find(|l| l.list == t.list && l.project.id == t.project.id) {
                    if t.level == 0 {
                        l.open.retain(|o| o.task.index != t.index);
                        d.open_tasks = d.open_tasks.saturating_sub(1);
                    } else if let Some(s) = l.open.iter_mut().flat_map(|o| o.subs.iter_mut()).find(|s| s.index == t.index) {
                        s.done = done;
                    }
                }
            }
            this.pindesk_home.read_at = Some(Instant::now());
            cx.notify();
        }))
        .into_any_element()
    }

    /// "+" on a task of a card: asks for the subtask's text and sends it to PinDesk, which writes it inside `parent`. It shows at
    /// once (not clickable until PinDesk's lists are read again, a moment later).
    fn pindesk_ask_subtask(&mut self, parent: pd::Task, window: &mut Window, cx: &mut Context<Self>) {
        if self.pindesk_home.adding {
            // the numbers may be old (see `adding`): this one is asked again after the read
            self.pindesk_home_refresh(true, cx);
            return;
        }
        use crate::prompt::{Button, Kind};
        let me = cx.entity().downgrade();
        let title = if parent.text.is_empty() { t!("Alt görev ekle").to_string() } else { format!("{} · {}", t!("Alt görev ekle"), parent.text) };
        let go = Button::new(t!("Ekle"), Kind::Primary, move |text, window, cx| {
            let text = text.unwrap_or_default();
            let text = text.trim().to_string();
            if text.is_empty() {
                return Err(t!("Bir şey yazın").to_string());
            }
            crate::pindesk::send(pd::add_subtask(&parent, &text), window, cx);
            let parent = parent.clone();
            let me = me.clone();
            let _ = me.update(cx, |v, cx| {
                v.pindesk_home.adding = true;
                if let Some(d) = v.pindesk_home.data.as_mut() {
                    if let Some(l) = d.lists.iter_mut().find(|l| l.list == parent.list && l.project.id == parent.project.id) {
                        // after what is already inside `parent`, one level deeper (PinDesk's own place for it)
                        if let Some(o) = l.open.iter_mut().find(|o| o.task.index == parent.index || o.subs.iter().any(|s| s.index == parent.index)) {
                            let at = match o.subs.iter().position(|s| s.index == parent.index) {
                                Some(i) => i + 1 + o.subs[i + 1..].iter().take_while(|s| s.level > parent.level).count(),
                                None => o.subs.len(),
                            };
                            let new = pd::Task { text: text.clone(), raw: text.clone(), done: false, level: parent.level + 1, index: usize::MAX, ..parent.clone() };
                            o.subs.insert(at, new);
                        }
                    }
                }
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(800)).await;
                    let _ = this.update(cx, |v, cx| v.pindesk_home_refresh(true, cx));
                })
                .detach();
            });
            Ok(())
        });
        crate::prompt::show(title, None, Some((String::new(), t!("Alt görev").to_string())), vec![go, Button::cancel()], window, cx);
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
