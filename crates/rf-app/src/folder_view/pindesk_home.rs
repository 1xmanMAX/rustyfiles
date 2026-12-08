//! PinDesk on the Home page: its quick actions (note, task, its windows), the open tasks under the title of the list each belongs
//! to (a click ticks one off), a line with the few chats touched last (a click opens one), the pending reminders and voice notes
//! (Done, Snooze), the saved work groups (a click opens one with its windows) and a row of the newest captures (a click pins one). No capture button: from here it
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

        // the open tasks, under the list each belongs to ("Groceries — Home chat"): the lists come in the order of their newest
        // task, which is the order PinDesk's data gives (newest list first)
        let mut groups: Vec<(pd::Project, String, String, Vec<pd::Task>)> = Vec::new();
        for task in &data.tasks {
            match groups.iter_mut().find(|g| g.0.id == task.project.id && g.1 == task.list) {
                Some(g) => g.3.push(task.clone()),
                None => groups.push((task.project.clone(), task.list.clone(), task.list_title.clone(), vec![task.clone()])),
            }
        }
        let mut tasks = v_flex().gap_2().min_w_0();
        if groups.is_empty() {
            tasks = tasks.child(div().px_2().py_1().text_sm().text_color(p.text_secondary).child(t!("Açık görev yok")));
        }
        for (g, (project, _, title, list)) in groups.into_iter().enumerate() {
            let head_title = if title.is_empty() { t!("Görev listesi").to_string() } else { title };
            let pr = project.clone();
            let mut group = v_flex().gap_0p5().min_w_0().child(
                h_flex()
                    .id(("pd-g", g))
                    .gap_1p5()
                    .px_2()
                    .min_w_0()
                    .cursor_pointer()
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Sohbeti PinDesk'te aç")).build(w, cx))
                    .child(Icon::new(L::ListChecks).size(px(13.)).text_color(p.accent))
                    .child(div().flex_none().max_w(px(360.)).truncate().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(head_title))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(p.text_tertiary).child(format!("— {}", project.name)))
                    .on_click(move |_, window, cx| crate::pindesk::send(pd::open_project(&pr), window, cx)),
            );
            for task in list {
                let t = task.clone();
                group = group.child(
                    h_flex()
                        .id(SharedString::from(format!("pd-t-{}-{}-{}", task.project.id, task.list, task.index)))
                        .gap_2()
                        .pl_5()
                        .pr_2()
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
                                d.tasks.retain(|x| !(x.list == t.list && x.index == t.index && x.project.id == t.project.id));
                                d.open_tasks = d.open_tasks.saturating_sub(1);
                            }
                            this.pindesk_home.read_at = Some(Instant::now());
                            cx.notify();
                        })),
                );
            }
            tasks = tasks.child(group);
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
            .gap_2()
            .p_3()
            .max_w(px(900.))
            .min_w_0()
            .rounded(theme::RADIUS)
            .bg(p.tile_bg)
            .border_1()
            .border_color(p.border)
            .child(div().text_xs().text_color(p.text_secondary).child(format!("{} ({})", t!("Açık görevler"), data.open_tasks)))
            .child(tasks);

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
        let _ = avail;
        let reminders = self.pindesk_reminders(&data, &p, cx);
        let groups = Self::pindesk_groups(&data, &p);
        let captures = self.pindesk_captures(&data, &p, cx);
        let body = v_flex()
            .gap_2()
            .when_some(reminders, |d, r| d.child(r))
            .child(tasks_card)
            .child(chats)
            .when_some(groups, |d, g| d.child(g))
            .when_some(captures, |d, c| d.child(c))
            .into_any_element();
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

    /// The pending reminders and voice notes, the soonest first: a click opens the message in its chat, "Done" ticks a task off and
    /// "Snooze" makes it go off again in [`SNOOZE_MIN`] minutes. Nothing when none is pending.
    fn pindesk_reminders(&mut self, data: &HomeData, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if data.reminders.is_empty() {
            return None;
        }
        let p = *p;
        let now = crate::pindesk::now_ms();
        let small = |id: SharedString, label: &'static str| {
            div()
                .id(id)
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded(theme::RADIUS_SM)
                .border_1()
                .border_color(p.border)
                .text_xs()
                .text_color(p.text_secondary)
                .cursor_pointer()
                .hover(|s| s.bg(p.tile_hover).text_color(p.text))
                .child(label)
        };
        let mut list = v_flex().gap_0p5().min_w_0();
        for r in &data.reminders {
            let key = format!("{}-{}-{}", r.project.id, r.message, r.task.map_or(-1, |i| i as i64));
            let icon = match r.kind {
                pd::ReminderKind::Task => L::ListChecks,
                pd::ReminderKind::Voice => L::Mic,
                pd::ReminderKind::Message => L::Bell,
            };
            let late = r.when < now;
            let text = if r.text.is_empty() { t!("Ses notu").to_string() } else { r.text.clone() };
            let (open_project, open_message) = (r.project.clone(), r.message.clone());
            let mut row = h_flex()
                .id(SharedString::from(format!("pd-r-{key}")))
                .gap_2()
                .px_2()
                .py_1()
                .min_w_0()
                .rounded(theme::RADIUS_SM)
                .hover(|s| s.bg(p.hover))
                .cursor_pointer()
                .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Sohbeti PinDesk'te aç")).build(w, cx))
                .on_click(move |_, window, cx| crate::pindesk::send(pd::open_message(&open_project, &open_message), window, cx))
                .child(Icon::new(icon).size(px(14.)).text_color(if late { p.danger } else { p.accent }))
                .child(div().flex_none().w(px(92.)).text_xs().text_color(if late { p.danger } else { p.text_secondary }).child(when_label(r.when, now)))
                .child(div().flex_1().min_w_0().truncate().text_sm().text_color(p.text).child(text))
                .child(div().flex_none().max_w(px(160.)).truncate().text_xs().text_color(p.text_tertiary).child(r.project.name.clone()));
            if r.task.is_some() {
                let done = r.clone();
                row = row.child(small(SharedString::from(format!("pd-rd-{key}")), t!("Bitti")).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(req) = pd::reminder_done(&done) {
                        crate::pindesk::send(req, window, cx);
                    }
                    this.pindesk_forget_reminder(&done, true, cx);
                })));
            }
            let later = r.clone();
            row = row.child(
                small(SharedString::from(format!("pd-rs-{key}")), t!("Ertele"))
                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("10 dakika sonra yeniden hatırlat")).build(w, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        crate::pindesk::send(pd::snooze(&later, SNOOZE_MIN), window, cx);
                        this.pindesk_forget_reminder(&later, false, cx);
                    })),
            );
            list = list.child(row);
        }
        let more = data.all_reminders.saturating_sub(data.reminders.len());
        if more > 0 {
            list = list.child(div().px_2().py_1().text_xs().text_color(p.text_tertiary).child(format!("+{more} {}", t!("hatırlatıcı daha"))));
        }
        Some(
            v_flex()
                .gap_2()
                .p_3()
                .max_w(px(900.))
                .min_w_0()
                .rounded(theme::RADIUS)
                .bg(p.tile_bg)
                .border_1()
                .border_color(p.border)
                .child(div().text_xs().text_color(p.text_secondary).child(format!("{} ({})", t!("Hatırlatıcılar"), data.all_reminders)))
                .child(list)
                .into_any_element(),
        )
    }

    /// A reminder answered here leaves the list at once (the next read brings what PinDesk wrote); a task ticked off leaves the
    /// open tasks too.
    fn pindesk_forget_reminder(&mut self, r: &pd::Reminder, task_done: bool, cx: &mut Context<Self>) {
        if let Some(d) = self.pindesk_home.data.as_mut() {
            d.reminders.retain(|x| x != r);
            d.all_reminders = d.all_reminders.saturating_sub(1);
            if task_done {
                let before = d.tasks.len();
                d.tasks.retain(|t| !(t.project.id == r.project.id && t.list == r.message && Some(t.index) == r.task));
                d.open_tasks = d.open_tasks.saturating_sub(before - d.tasks.len());
            }
        }
        self.pindesk_home.read_at = Some(Instant::now());
        cx.notify();
    }

    /// The saved work groups as one line of chips: a click opens the group, its windows where they were.
    fn pindesk_groups(data: &HomeData, p: &Palette) -> Option<AnyElement> {
        if data.groups.is_empty() {
            return None;
        }
        let p = *p;
        let mut line = h_flex().flex_wrap().gap_1p5().items_center().max_w(px(900.));
        line = line.child(div().text_xs().text_color(p.text_tertiary).mr_1().child(t!("Gruplar")));
        for (i, g) in data.groups.iter().enumerate() {
            let name = g.name.clone();
            let tip: String = {
                let mut t = format!("{} · {} {}", t!("Pencereleriyle aç"), g.visible, t!("öğe"));
                for f in g.files.iter().take(8) {
                    t.push('\n');
                    t.push_str(&f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| f.display().to_string()));
                }
                t
            };
            line = line.child(
                h_flex()
                    .id(("pd-grp", i))
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .max_w(px(220.))
                    .rounded(theme::RADIUS_SM)
                    .border_1()
                    .border_color(p.border)
                    .text_xs()
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover).text_color(p.text))
                    .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
                    .child(Icon::new(L::LayoutPanelLeft).size(px(12.)).text_color(p.accent))
                    .child(div().min_w_0().truncate().child(g.name.clone()))
                    .child(div().flex_none().text_color(p.text_tertiary).child(g.members.to_string()))
                    .on_click(move |_, window, cx| crate::pindesk::send(pd::group_open(&name), window, cx)),
            );
        }
        Some(line.into_any_element())
    }

    /// The newest captures as one row of thumbnails (a click pins one on screen, as a double click in PinDesk's gallery does), and
    /// the gallery at its end.
    fn pindesk_captures(&mut self, data: &HomeData, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if data.captures.is_empty() {
            return None;
        }
        let p = *p;
        const SIDE: f32 = 84.;
        let mut row = h_flex().gap_2().items_center().max_w(px(900.)).overflow_hidden();
        for (i, c) in data.captures.iter().enumerate() {
            let name = c.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let entry = Entry::new(&name, rf_core::EntryKind::File, c.size, c.modified_ms, c.modified_ms, 0x20);
            let dir = c.path.parent().map(Path::to_path_buf).unwrap_or_default();
            let picture = if c.is_video() { None } else { self.images.update(cx, |ic, cx| ic.thumbnail(&dir, &entry, 128, cx)) };
            let path = c.path.clone();
            let video = c.is_video();
            row = row.child(
                div()
                    .id(("pd-cap", i))
                    .flex_none()
                    .size(px(SIDE))
                    .rounded(theme::RADIUS_SM)
                    .overflow_hidden()
                    .bg(p.tile_bg)
                    .border_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.border_color(p.accent))
                    .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(format!("{name}\n{}", if video { t!("PinDesk'te aç") } else { t!("Ekranda sabitle") })).build(w, cx))
                    .child(match picture {
                        Some(im) => img(im).size(px(SIDE - 2.)).object_fit(ObjectFit::Cover).into_any_element(),
                        None => Icon::new(if video { L::Film } else { L::Image }).size(px(22.)).text_color(p.text_tertiary).into_any_element(),
                    })
                    // a video has nothing to pin: PinDesk shows it
                    .on_click(move |_, window, cx| crate::pindesk::send(if video { pd::open_file(&path) } else { pd::pin(&path) }, window, cx)),
            );
        }
        row = row.child(
            v_flex()
                .id("pd-cap-gallery")
                .flex_none()
                .size(px(SIDE))
                .gap_1()
                .items_center()
                .justify_center()
                .rounded(theme::RADIUS_SM)
                .border_1()
                .border_color(p.border)
                .text_xs()
                .text_color(p.text_secondary)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover).text_color(p.text))
                .child(Icon::new(L::Images).size(px(18.)).text_color(p.accent))
                .child(t!("Galeri"))
                .on_click(|_, window, cx| crate::pindesk::send(pd::window("galeria"), window, cx)),
        );
        Some(
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(p.text_tertiary).child(t!("Son yakalamalar")))
                .child(row)
                .into_any_element(),
        )
    }
}

/// What "Snooze" on Home puts off a reminder by: the "+10 min" of PinDesk's own notification.
const SNOOZE_MIN: u32 = 10;

/// When a reminder goes off, as a short local time: "14:30" today, "Tomorrow 09:00", "12.08 09:00" otherwise.
fn when_label(utc_ms: i64, now_ms: i64) -> String {
    use chrono::{Local, TimeZone as _};
    let (Some(at), Some(now)) = (Local.timestamp_millis_opt(utc_ms).single(), Local.timestamp_millis_opt(now_ms).single()) else { return String::new() };
    let days = (at.date_naive() - now.date_naive()).num_days();
    match days {
        0 => at.format("%H:%M").to_string(),
        1 => format!("{} {}", t!("Yarın"), at.format("%H:%M")),
        -1 => format!("{} {}", t!("Dün"), at.format("%H:%M")),
        _ => at.format("%d.%m %H:%M").to_string(),
    }
}
