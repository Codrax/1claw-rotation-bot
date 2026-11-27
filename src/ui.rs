use crate::app::{App, View};
use crate::rotate::{self, ItemResult, Outcome};
use crate::rules::{FILE_NAME, Item, Rule, Strategy, rule_matches};
use crate::theme::{self, Role, Scheme, chip, dialog, field_label, segmented};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use std::time::Duration;

fn pane(sc: &Scheme) -> egui::Frame {
    egui::Frame::new().fill(sc.surface_container_low).inner_margin(Margin { left: 0, right: 12, top: 0, bottom: 12 })
}

fn sheet(ui: &mut egui::Ui, sc: &Scheme, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(sc.surface).corner_radius(CornerRadius::same(24)).inner_margin(Margin::same(22)).show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        add(ui)
    });
}

fn right_row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 44.0), egui::Layout::right_to_left(egui::Align::Center), add);
}

fn strat_color(sc: &Scheme, s: Strategy) -> (Color32, Role) {
    match s {
        Strategy::Generate => (sc.primary, Role::Primary),
        Strategy::Server => (sc.tertiary, Role::Tertiary),
        Strategy::Command => (sc.on_secondary_container, Role::Secondary),
        Strategy::Manual => (sc.error, Role::Error),
    }
}

fn outcome_chip(ui: &mut egui::Ui, sc: &Scheme, r: &ItemResult) {
    match &r.outcome {
        Outcome::Rotated { version } => chip(ui, sc, &format!("✅ v{} ⏵ v{version}", r.old_version), Role::Success),
        Outcome::Planned => chip(ui, sc, "🕑 would rotate", Role::Secondary),
        Outcome::Manual => chip(ui, sc, "✋ needs a human", Role::Tertiary),
        Outcome::Failed { error } => chip(ui, sc, &format!("❌ {}", error.chars().take(60).collect::<String>()), Role::Error),
    }
}

/// left aligned widget in a fixed width slot (add_sized centers)
fn fixed(ui: &mut egui::Ui, w: f32, l: egui::Label) {
    ui.allocate_ui_with_layout(egui::vec2(w, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(w);
        ui.add(l);
    });
}

fn left_text(d: Option<i64>) -> String {
    match d {
        None => "no expiry".into(),
        Some(d) if d < 0 => format!("expired {} d ago", -d),
        Some(0) => "expires today".into(),
        Some(1) => "1 day left".into(),
        Some(d) => format!("{d} days left"),
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let sc = theme::scheme(ctx);
    drawer(app, ctx, &sc);
    egui::CentralPanel::default().frame(pane(&sc)).show(ctx, |ui| {
        sheet(ui, &sc, |ui| match app.view {
            View::Upcoming => upcoming(app, ui, &sc),
            View::Rules => rules(app, ui, &sc),
            View::Runs => runs(app, ui, &sc),
            View::Action => action(app, ui, &sc),
        });
    });
    confirm(app, ctx, &sc);
}

fn drawer(app: &mut App, ctx: &egui::Context, sc: &Scheme) {
    egui::SidePanel::left("nav")
        .resizable(false)
        .show_separator_line(false)
        .exact_width(240.0)
        .frame(sc.panel(sc.surface_container_low).inner_margin(Margin::symmetric(12, 12)))
        .show(ctx, |ui| {
            let now = chrono::Utc::now();
            let due = app.items.iter().filter(|i| i.due(app.cfg.days_ahead, now)).count();
            let dirty = app.cfg != app.saved_cfg;
            for (v, l) in [
                (View::Upcoming, format!("📅   Upcoming{}", if due > 0 { format!("  ·  {due} due") } else { String::new() })),
                (View::Rules, format!("⚙   Rules{}", if dirty { "  ·  unsaved" } else { "" })),
                (View::Runs, format!("📜   Runs  ·  {}", app.runs.len())),
                (View::Action, "🚀   GitHub Action".to_string()),
            ] {
                if theme::nav_item(ui, sc, &l, app.view == v, 48.0).clicked() {
                    app.view = v;
                }
            }
            ui.add_space(14.0);
            ui.separator();
            ui.add_space(8.0);
            field_label(ui, sc, "LAST RUN");
            match app.runs.first() {
                Some(r) => {
                    ui.label(RichText::new(rotate::headline(r)).color(sc.on_surface));
                    ui.label(RichText::new(r.finished.replace('T', " ").trim_end_matches('Z').to_string()).small().color(sc.on_surface_variant));
                }
                None => {
                    ui.label(RichText::new("never").color(sc.on_surface_variant));
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                ui.label(RichText::new(format!("rotates anything expiring within {} days, new expiry +{} days", app.cfg.days_ahead, app.cfg.extend_days)).small().color(sc.on_surface_variant));
            });
        });
}

// --- upcoming ---

fn tile(ui: &mut egui::Ui, sc: &Scheme, n: usize, label: &str, color: Color32, w: f32) {
    sc.card(1).show(ui, |ui| {
        ui.set_width(w);
        ui.label(RichText::new(n.to_string()).size(28.0).strong().color(color));
        ui.label(RichText::new(label).small().color(sc.on_surface_variant));
    });
}

fn upcoming(app: &mut App, ui: &mut egui::Ui, sc: &Scheme) {
    let now = chrono::Utc::now();
    let ahead = app.cfg.days_ahead;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new("Upcoming rotations").size(22.0).color(sc.on_surface));
            ui.label(RichText::new(format!("{} secrets in {} vaults", app.items.len(), app.items.iter().map(|i| &i.vault).collect::<std::collections::HashSet<_>>().len())).color(sc.on_surface_variant));
        });
        right_row(ui, |ui| {
            let running = app.live.is_some();
            let ok = app.client.is_some() && !running;
            if ui.add_enabled(ok, sc.filled(if running { "Rotating..." } else { "▶   Rotate due now" }).min_size(egui::vec2(0.0, 44.0))).clicked() {
                app.confirm_run = Some(None);
            }
            if ui.add_enabled(ok, sc.tonal("Dry run")).clicked() {
                app.start_run(true, None);
                app.view = View::Runs;
            }
        });
    });
    ui.add_space(12.0);
    let over = app.items.iter().filter(|i| i.days_left(now).is_some_and(|d| d < 0)).count();
    let due = app.items.iter().filter(|i| i.due(ahead, now)).count() - over;
    let month = app.items.iter().filter(|i| !i.due(ahead, now) && i.days_left(now).is_some_and(|d| d <= 30)).count();
    let none = app.items.iter().filter(|i| i.expires.is_none()).count();
    let w = ((ui.available_width() - 36.0) / 4.0 - 32.0).max(60.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        tile(ui, sc, over, "expired", if over > 0 { sc.error } else { sc.on_surface }, w);
        tile(ui, sc, due, &format!("due (next {ahead} days)"), if due > 0 { sc.tertiary } else { sc.on_surface }, w);
        tile(ui, sc, month, "later this month", sc.on_surface, w);
        tile(ui, sc, none, "no expiry set", sc.on_surface_variant, w);
    });
    ui.add_space(12.0);
    runway(app, ui, sc);
    ui.add_space(12.0);

    let live: Vec<ItemResult> = app.live.as_ref().map(|l| l.1.clone()).unwrap_or_default();
    let last: Vec<ItemResult> = app.runs.first().map(|r| r.results.clone()).unwrap_or_default();
    let mut rotate_one = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for it in &app.items {
            let name = it.name();
            let flash = app.flash.as_ref().filter(|f| f.0 == name).map(|f| f.1.elapsed().as_secs_f32()).unwrap_or(9.0);
            let mut bg = if it.due(ahead, now) { theme::mix(sc.surface, sc.tertiary_container, 0.35) } else { sc.surface_container_low };
            if flash < 2.5 {
                bg = theme::mix(bg, sc.success_container, 1.0 - flash / 2.5);
            }
            egui::Frame::new().fill(bg).corner_radius(CornerRadius::same(14)).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let d = it.days_left(now);
                    let dot = match d {
                        Some(x) if x < 0 => sc.error,
                        _ if it.due(ahead, now) => sc.tertiary,
                        None => sc.outline_variant,
                        _ => sc.success,
                    };
                    let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 20.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 5.0, dot);
                    fixed(ui, 310.0, egui::Label::new(RichText::new(&name).monospace().color(sc.on_surface)).truncate());
                    fixed(ui, 120.0, egui::Label::new(RichText::new(left_text(d)).color(if d.is_some_and(|x| x < 0) { sc.error } else { sc.on_surface_variant })));
                    chip(ui, sc, it.strategy.label(), strat_color(sc, it.strategy).1);
                    let rule = it.rule.map(|i| app.cfg.rules[i].pattern.clone()).unwrap_or_else(|| "no rule".into());
                    ui.label(RichText::new(format!("v{} · {rule}", it.secret.version)).small().color(sc.on_surface_variant));
                    if let Some(r) = live.iter().chain(last.iter()).find(|r| r.name == name) {
                        outcome_chip(ui, sc, r);
                    }
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 26.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if it.strategy != Strategy::Manual && ui.add_enabled(app.live.is_none(), sc.text_button("🔄 Rotate now", sc.primary)).clicked() {
                            rotate_one = Some(name.clone());
                        }
                    });
                });
            });
            ui.add_space(4.0);
        }
    });
    if let Some(n) = rotate_one {
        app.confirm_run = Some(Some(n));
    }
}

/// -7 .. +60 days, every secret with an expiry as a dot, the rotation window shaded
fn runway(app: &App, ui: &mut egui::Ui, sc: &Scheme) {
    let now = chrono::Utc::now();
    let (lo, hi) = (-7.0f32, 60.0f32);
    sc.card(0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        field_label(ui, sc, "EXPIRY RUNWAY");
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 120.0), egui::Sense::hover());
        let p = ui.painter();
        let x = |d: f32| rect.left() + (d - lo) / (hi - lo) * rect.width();
        let base = rect.bottom() - 20.0;
        // window that the next run will rotate
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(x(lo), rect.top()), egui::pos2(x(0.0), base)), CornerRadius::same(6), sc.error_container.gamma_multiply(0.35));
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(x(0.0), rect.top()), egui::pos2(x(app.cfg.days_ahead as f32), base)), CornerRadius::same(6), sc.tertiary_container.gamma_multiply(0.6));
        p.line_segment([egui::pos2(rect.left(), base), egui::pos2(rect.right(), base)], Stroke::new(1.0f32, sc.outline_variant));
        for d in [-7, 0, 7, 14, 30, 45, 60] {
            let xx = x(d as f32);
            p.line_segment([egui::pos2(xx, base), egui::pos2(xx, base + 4.0)], Stroke::new(1.0f32, sc.outline));
            let lab = if d == 0 { "today".to_string() } else { format!("{d:+} d") };
            p.text(egui::pos2(xx, base + 12.0), egui::Align2::CENTER_CENTER, lab, egui::FontId::proportional(11.0), sc.on_surface_variant);
        }
        p.line_segment([egui::pos2(x(0.0), rect.top()), egui::pos2(x(0.0), base)], Stroke::new(1.5f32, sc.on_surface_variant));
        // stack dots that land on the same spot
        let mut used: Vec<(f32, f32)> = vec![];
        let mut tip = None;
        for it in app.items.iter().filter(|i| i.expires.is_some()) {
            let e = it.expires.unwrap();
            let d = ((e - now).num_seconds() as f32 / 86400.0).clamp(lo, hi);
            let xx = x(d);
            let mut y = base - 12.0;
            while used.iter().any(|(ux, uy)| (ux - xx).abs() < 12.0 && (uy - y).abs() < 1.0) {
                y -= 14.0;
            }
            used.push((xx, y));
            let pos = egui::pos2(xx, y.max(rect.top() + 6.0));
            let (c, _) = strat_color(sc, it.strategy);
            p.circle_filled(pos, 5.5, c);
            if resp.hover_pos().is_some_and(|h| h.distance(pos) < 7.0) {
                p.circle_stroke(pos, 8.0, Stroke::new(1.5f32, sc.on_surface));
                tip = Some(format!("{}\n{} · {}", it.name(), left_text(it.days_left(now)), it.strategy.label()));
            }
        }
        if let Some(t) = tip {
            resp.on_hover_text(t);
        }
        ui.horizontal(|ui| {
            for s in Strategy::ALL {
                let (r, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.5, strat_color(sc, s).0);
                ui.label(RichText::new(s.label()).small().color(sc.on_surface_variant));
            }
            ui.label(RichText::new(format!("· shaded = rotated on the next run ({} days)", app.cfg.days_ahead)).small().color(sc.on_surface_variant));
        });
    });
}

// --- rules ---

fn rules(app: &mut App, ui: &mut egui::Ui, sc: &Scheme) {
    let dirty = app.cfg != app.saved_cfg;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(RichText::new("Rules").size(22.0).color(sc.on_surface));
            ui.label(RichText::new(format!("Same format as {FILE_NAME} in your repo. First matching rule wins.")).color(sc.on_surface_variant));
        });
        right_row(ui, |ui| {
            if ui.add_enabled(dirty, sc.filled("💾  Save")).clicked() {
                app.save_cfg();
            }
            if ui.add_enabled(dirty, sc.text_button("Revert", sc.primary)).clicked() {
                app.cfg = app.saved_cfg.clone();
                app.replan();
            }
        });
    });
    ui.add_space(10.0);
    let mut changed = false;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        sc.card(1).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("top").num_columns(4).spacing([18.0, 10.0]).show(ui, |ui| {
                field_label(ui, sc, "Rotate when expiring within");
                changed |= ui.add(egui::DragValue::new(&mut app.cfg.days_ahead).range(0..=365).suffix(" days")).changed();
                field_label(ui, sc, "New versions expire after");
                changed |= ui.add(egui::DragValue::new(&mut app.cfg.extend_days).range(0..=3650).suffix(" days")).changed();
                ui.end_row();
                field_label(ui, sc, "If no rule matches");
                egui::ComboBox::from_id_salt("unmatched").selected_text(app.cfg.unmatched.label()).show_ui(ui, |ui| {
                    for s in Strategy::ALL {
                        changed |= ui.selectable_value(&mut app.cfg.unmatched, s, s.label()).changed();
                    }
                });
                field_label(ui, sc, "Slack / Discord webhook");
                changed |= ui.add(egui::TextEdit::singleline(&mut app.cfg.webhook).hint_text("$ROTATION_WEBHOOK or https://...").desired_width(260.0)).changed();
                ui.end_row();
            });
        });
        ui.add_space(10.0);
        let n = app.cfg.rules.len();
        let mut remove = None;
        let mut swap = None;
        for i in 0..n {
            let matches = app.items.iter().filter(|it| rule_matches(&app.cfg.rules[i].pattern, &it.vault, &it.secret.path)).count();
            let wins = app.items.iter().filter(|it| it.rule == Some(i)).count();
            let r = &mut app.cfg.rules[i];
            sc.card(0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}", i + 1)).size(18.0).strong().color(sc.primary));
                    changed |= ui.add(egui::TextEdit::singleline(&mut r.pattern).font(egui::TextStyle::Monospace).hint_text("vault:path/**").desired_width(260.0).margin(Margin::symmetric(10, 8))).changed();
                    let mut s = r.strategy;
                    segmented(ui, sc, &mut s, &[(Strategy::Generate, "generate"), (Strategy::Server, "server"), (Strategy::Command, "command"), (Strategy::Manual, "manual")]);
                    if s != r.strategy {
                        r.strategy = s;
                        changed = true;
                    }
                    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(sc.text_button("✖", sc.error)).on_hover_text("remove").clicked() {
                            remove = Some(i);
                        }
                        if i + 1 < n && ui.add(sc.text_button("⏷", sc.on_surface_variant)).clicked() {
                            swap = Some((i, i + 1));
                        }
                        if i > 0 && ui.add(sc.text_button("⏶", sc.on_surface_variant)).clicked() {
                            swap = Some((i - 1, i));
                        }
                        ui.label(RichText::new(format!("{wins} used · {matches} match")).small().color(sc.on_surface_variant));
                    });
                });
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    match r.strategy {
                        Strategy::Generate | Strategy::Server => {
                            field_label(ui, sc, "length");
                            changed |= ui.add(egui::DragValue::new(&mut r.length).range(8..=1024)).changed();
                            field_label(ui, sc, "charset");
                            egui::ComboBox::from_id_salt(("cs", i)).selected_text(r.charset.clone()).show_ui(ui, |ui| {
                                for c in ["alphanumeric", "hex", "base64", "ascii"] {
                                    changed |= ui.selectable_value(&mut r.charset, c.to_string(), c).changed();
                                }
                            });
                            ui.label(RichText::new(if r.strategy == Strategy::Server { "1Claw generates it" } else { "generated here with the OS RNG" }).small().color(sc.on_surface_variant));
                        }
                        Strategy::Command => {
                            field_label(ui, sc, "command");
                            changed |= ui.add(egui::TextEdit::singleline(&mut r.command).font(egui::TextStyle::Monospace).hint_text("./rotate.sh  (prints the new value)").desired_width(380.0)).changed();
                        }
                        Strategy::Manual => {
                            ui.label(RichText::new("not rotated automatically: listed as \"needs a human\" and opens an issue in CI").small().color(sc.on_surface_variant));
                        }
                    }
                });
                if r.strategy != Strategy::Manual {
                    ui.horizontal(|ui| {
                        ui.add_space(22.0);
                        field_label(ui, sc, "after");
                        changed |= ui.add(egui::TextEdit::singleline(&mut r.after).font(egui::TextStyle::Monospace).hint_text("optional: restart / redeploy").desired_width(380.0)).changed();
                    });
                }
            });
            ui.add_space(6.0);
        }
        if let Some(i) = remove {
            app.cfg.rules.remove(i);
            changed = true;
        }
        if let Some((a, b)) = swap {
            app.cfg.rules.swap(a, b);
            changed = true;
        }
        if ui.add(sc.tonal("+  Add rule")).clicked() {
            app.cfg.rules.push(Rule::default());
            changed = true;
        }
    });
    if changed {
        app.replan();
    }
}

// --- runs ---

fn runs(app: &mut App, ui: &mut egui::Ui, sc: &Scheme) {
    ui.label(RichText::new("Runs").size(22.0).color(sc.on_surface));
    ui.label(RichText::new("Runs from this app and from rotation-bot run on this machine. CI runs show up in the Actions tab.").color(sc.on_surface_variant));
    ui.add_space(10.0);
    if let Some((dry, res, t)) = &app.live {
        sc.card(2).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().color(sc.primary));
                ui.label(RichText::new(if *dry { "Dry run..." } else { "Rotating..." }).size(17.0).color(sc.on_surface));
                ui.label(RichText::new(format!("{:.1} s", t.elapsed().as_secs_f32())).color(sc.on_surface_variant));
            });
            for r in res {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&r.name).monospace().color(sc.on_surface));
                    outcome_chip(ui, sc, r);
                });
            }
        });
        ui.add_space(10.0);
    }
    if app.runs.is_empty() {
        ui.label(RichText::new("No runs yet. Try a dry run from Upcoming.").color(sc.on_surface_variant));
        return;
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(300.0);
            egui::ScrollArea::vertical().id_salt("runs").auto_shrink([false, false]).show(ui, |ui| {
                for (i, r) in app.runs.iter().enumerate() {
                    let sel = i == app.run_sel;
                    let fill = if sel { sc.secondary_container } else { sc.surface_container_low };
                    let resp = egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(14)).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let c = if r.failed() > 0 { sc.error } else if r.manual() > 0 { sc.tertiary } else { sc.success };
                            let (rr, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
                            ui.painter().circle_filled(rr.center(), 4.5, c);
                            ui.label(RichText::new(r.finished.get(..16).unwrap_or(&r.finished).replace('T', " ")).color(sc.on_surface));
                            if r.dry_run {
                                chip(ui, sc, "dry run", Role::Neutral);
                            }
                        });
                        ui.label(RichText::new(rotate::headline(r)).small().color(sc.on_surface_variant));
                    });
                    if resp.response.interact(egui::Sense::click()).clicked() {
                        app.run_sel = i;
                    }
                    ui.add_space(4.0);
                }
            });
        });
        ui.add_space(12.0);
        ui.vertical(|ui| {
            let Some(r) = app.runs.get(app.run_sel) else { return };
            sc.card(1).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(rotate::headline(r)).size(18.0).color(sc.on_surface));
                ui.label(RichText::new(format!("{} secrets checked · {}", r.checked, r.finished.replace('T', " ").trim_end_matches('Z'))).small().color(sc.on_surface_variant));
                ui.add_space(8.0);
                for x in &r.results {
                    ui.horizontal(|ui| {
                        fixed(ui, 290.0, egui::Label::new(RichText::new(&x.name).monospace().color(sc.on_surface)).truncate());
                        chip(ui, sc, x.strategy.label(), strat_color(sc, x.strategy).1);
                        outcome_chip(ui, sc, x);
                    });
                }
                ui.add_space(8.0);
                if ui.add(sc.tonal("⎘  Copy as Markdown")).clicked() {
                    ui.ctx().copy_text(rotate::markdown(r));
                }
            });
        });
    });
}

// --- github action ---

fn code(ui: &mut egui::Ui, sc: &Scheme, id: &str, text: &str, height: f32) -> bool {
    let mut copy = false;
    egui::Frame::new().fill(sc.surface_container_highest).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            field_label(ui, sc, id);
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 20.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                copy = ui.add(sc.text_button("⎘ Copy", sc.primary)).clicked();
            });
        });
        egui::ScrollArea::vertical().id_salt(id).max_height(height).show(ui, |ui| {
            // read-only TextEdit keeps the yaml indentation, a wrapped Label doesn't
            let mut t = text;
            ui.add(egui::TextEdit::multiline(&mut t).font(egui::TextStyle::Monospace).frame(false).desired_width(f32::INFINITY));
        });
    });
    if copy {
        ui.ctx().copy_text(text.to_string());
    }
    copy
}

fn action(app: &mut App, ui: &mut egui::Ui, sc: &Scheme) {
    ui.label(RichText::new("Run it every day in GitHub Actions").size(22.0).color(sc.on_surface));
    ui.label(RichText::new("Add these two files to a repo, plus an ONECLAW_API_KEY secret. Failed or manual rotations open an issue, and a Slack/Discord webhook gets a summary.").color(sc.on_surface_variant));
    ui.add_space(10.0);
    let toml = app.cfg.to_toml();
    let mut copied = false;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.columns(2, |cols| {
            copied |= code(&mut cols[0], sc, ".github/workflows/rotate-secrets.yml", crate::cli::WORKFLOW, 380.0);
            copied |= code(&mut cols[1], sc, FILE_NAME, &toml, 380.0);
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            field_label(ui, sc, "Repo folder");
            ui.add(egui::TextEdit::singleline(&mut app.settings.repo).hint_text("~/code/my-app").desired_width(360.0).margin(Margin::symmetric(10, 8)));
            if ui.add_enabled(!app.settings.repo.trim().is_empty(), sc.filled("Write both files")).clicked() {
                write_repo(app);
            }
        });
        ui.add_space(10.0);
        code(ui, sc, "README badge", "![secrets](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/OWNER/REPO/main/.github/rotation-badge.json)", 60.0);
    });
    if copied {
        app.info("Copied");
    }
}

fn write_repo(app: &mut App) {
    let raw = app.settings.repo.trim();
    let dir = match raw.strip_prefix("~/") {
        Some(rest) => directories::UserDirs::new().map(|u| u.home_dir().join(rest)).unwrap_or_else(|| raw.into()),
        None => std::path::PathBuf::from(raw),
    };
    if !dir.is_dir() {
        app.error(format!("{} isn't a folder", dir.display()));
        return;
    }
    let wf = dir.join(".github/workflows/rotate-secrets.yml");
    let _ = std::fs::create_dir_all(wf.parent().unwrap());
    let r = std::fs::write(&wf, crate::cli::WORKFLOW).and_then(|_| std::fs::write(dir.join(FILE_NAME), app.cfg.to_toml()));
    app.settings.save();
    match r {
        Ok(_) => app.info(format!("Wrote the workflow and {FILE_NAME} into {}", dir.display())),
        Err(e) => app.error(e.to_string()),
    }
}

fn confirm(app: &mut App, ctx: &egui::Context, sc: &Scheme) {
    let Some(only) = app.confirm_run.clone() else { return };
    let now = chrono::Utc::now();
    let list: Vec<&Item> = match &only {
        Some(n) => app.items.iter().filter(|i| &i.name() == n).collect(),
        None => app.items.iter().filter(|i| i.due(app.cfg.days_ahead, now)).collect(),
    };
    let auto = list.iter().filter(|i| i.strategy != Strategy::Manual).count();
    let names: Vec<String> = list.iter().map(|i| format!("{}  ({})", i.name(), i.strategy.label())).collect();
    let mut go = false;
    let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    dialog(ctx, if only.is_some() { "Rotate this secret?" } else { "Rotate everything due?" }, |ui| {
        ui.set_width(440.0);
        ui.label(RichText::new(format!("{auto} secret{} get a new value in 1Claw. Anything still using the old value needs to pick up the new one.", if auto == 1 { "" } else { "s" })).color(sc.on_surface_variant));
        ui.add_space(8.0);
        for n in names.iter().take(10) {
            ui.label(RichText::new(n).monospace().small().color(sc.on_surface));
        }
        ui.add_space(12.0);
        right_row(ui, |ui| {
            go = ui.add_enabled(auto > 0, sc.filled("🔄  Rotate")).clicked();
            close |= ui.add(sc.text_button("Cancel", sc.primary)).clicked();
        });
    });
    if go {
        app.start_run(false, only);
        close = true;
    }
    if close {
        app.confirm_run = None;
    }
    ctx.request_repaint_after(Duration::from_millis(200));
}
