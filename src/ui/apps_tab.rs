//! Apps tab (macOS): every application bundle with its total footprint
//! (bundle + leftovers) and when it was last launched. Sort by size or least
//! used, mark, and deep-uninstall through the global clean.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::App;
use crate::apps::{ago, AppSort};

use super::{ellipsize, human, spinner, titled_block, usage_bar};

const BAR_WIDTH: usize = 12;

/// `detail_slot`: see `cache_tab::render`.
pub fn render(frame: &mut Frame, app: &App, area: Rect, detail_slot: Option<Rect>) {
    let detail_height = if detail_slot.is_some() { 0 } else { 7 };
    let [summary_area, list_area, own_detail] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(detail_height),
    ])
    .areas(area);
    let detail_area = detail_slot.unwrap_or(own_detail);

    render_summary(frame, app, summary_area);
    render_list(frame, app, list_area);
    render_detail(frame, app, detail_area);
}

fn render_summary(frame: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    if app.apps.is_empty() {
        return;
    }
    let bundles: u64 = app.apps.iter().map(|a| a.app_size).sum();
    let leftovers: u64 = app.apps.iter().map(|a| a.leftover_size()).sum();
    let line = Line::from(vec![
        Span::raw(" "),
        Span::styled(
            format!("{} apps · {}", app.apps.len(), human(bundles + leftovers)),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled("   ● bundles ", Style::default().fg(t.dir)),
        Span::styled(human(bundles), Style::default().fg(t.muted)),
        Span::styled("   ● leftovers ", Style::default().fg(t.warn)),
        Span::styled(human(leftovers), Style::default().fg(t.muted)),
    ]);
    frame.render_widget(Paragraph::new(line), area);
}

fn render_list(frame: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let mut title = format!(
        "Applications — {} shown · sort: {}",
        app.app_view.len(),
        app.app_sort.label()
    );
    if !app.app_filter.is_empty() || app.app_filter_input {
        title.push_str(&format!(" · filter: {}", app.app_filter));
        if app.app_filter_input {
            title.push('▏');
        }
    }
    if !app.app_marked.is_empty() {
        title.push_str(&format!(
            " · {} marked (~{})",
            app.app_marked.len(),
            human(app.marked_apps_total())
        ));
    }
    let block = titled_block(t, &title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.app_loading {
        frame.render_widget(
            Paragraph::new(Span::styled(
                format!("{} Taking inventory of apps and their leftovers…", spinner(app)),
                Style::default().fg(t.accent),
            )),
            inner,
        );
        return;
    }
    if app.app_view.is_empty() {
        let msg = if app.apps.is_empty() {
            "No apps found. r reloads."
        } else {
            "Nothing matches the filter. Esc clears it."
        };
        frame.render_widget(
            Paragraph::new(Span::styled(msg, Style::default().fg(t.muted))),
            inner,
        );
        return;
    }

    let max_size = app
        .app_view
        .iter()
        .map(|&i| app.apps[i].total_size())
        .max()
        .unwrap_or(1)
        .max(1);

    let visible = inner.height as usize;
    let offset = app.app_cursor.saturating_sub(visible.saturating_sub(1));
    // marker(2) + box(4) + size(12) + bar + used(10) + leftover col(14)
    let fixed = 2 + 4 + 12 + BAR_WIDTH + 10 + 14;
    let name_w = (inner.width as usize).saturating_sub(fixed + 2).clamp(12, 40);

    let items: Vec<ListItem> = app
        .app_view
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible)
        .map(|(row, &idx)| {
            let a = &app.apps[idx];
            let cursor_here = row == app.app_cursor;
            let checked = app.app_marked.contains(&a.id);
            let total = a.total_size();
            let frac = total as f64 / max_size as f64;

            let name_style = if cursor_here {
                Style::default().fg(t.on_accent).bg(t.accent).add_modifier(Modifier::BOLD)
            } else if checked {
                Style::default().fg(t.danger).add_modifier(Modifier::BOLD)
            } else if a.protected.is_some() {
                Style::default().fg(t.faint)
            } else {
                Style::default().fg(t.text)
            };
            // Highlight the column the list is sorted by.
            let used_color = if app.app_sort == AppSort::LeastUsed { t.accent } else { t.muted };
            let size_color = if app.app_sort == AppSort::Size { t.accent } else { t.muted };

            let mut spans = vec![
                Span::styled(
                    if cursor_here { "▸ " } else { "  " },
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    if checked { "[■] " } else { "[ ] " },
                    Style::default()
                        .fg(if checked { t.danger } else { t.faint })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{:>11} ", human(total)), Style::default().fg(size_color)),
                Span::styled(usage_bar(frac, BAR_WIDTH), Style::default().fg(t.bar_color(frac))),
                Span::styled(format!(" {:>8} ", ago(a.last_used)), Style::default().fg(used_color)),
                Span::styled(
                    format!(" {:<name_w$}", ellipsize(&a.name, name_w)),
                    name_style,
                ),
            ];
            if a.protected.is_some() {
                spans.push(Span::styled("  ▲ system", Style::default().fg(t.danger)));
            } else if a.removable_leftovers().next().is_some() {
                spans.push(Span::styled(
                    format!("  +{} leftover", human(a.leftover_size())),
                    Style::default().fg(t.warn),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();

    frame.render_widget(List::new(items), inner);
}

fn render_detail(frame: &mut Frame, app: &App, area: Rect) {
    let t = &app.theme;
    let block = titled_block(t, "What deep uninstall removes");
    let Some(a) = app.app_at_cursor() else {
        frame.render_widget(block, area);
        return;
    };
    let mut lines = vec![Line::from(vec![
        Span::styled(
            format!("{} {}", a.name, a.version),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "  — {} · last used {}",
                a.bundle_id.as_deref().unwrap_or("no bundle id"),
                ago(a.last_used)
            ),
            Style::default().fg(t.muted),
        ),
    ])];
    if let Some(why) = a.protected {
        lines.push(Line::from(Span::styled(
            format!("  ▲ {why} — Silt won't mark this for removal."),
            Style::default().fg(t.danger).add_modifier(Modifier::BOLD),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            format!("  {}  {}", human(a.app_size), a.path.display()),
            Style::default().fg(t.muted),
        )));
        // Biggest leftovers first; the plan in the Log tab lists them all.
        let mut left: Vec<_> = a.leftovers.iter().collect();
        left.sort_by_key(|l| (l.blocked.is_some(), std::cmp::Reverse(l.size)));
        // Inner rows minus header, bundle line, "… more" and the sudo note.
        let room = (area.height as usize)
            .saturating_sub(2 + 3 + usize::from(a.needs_root))
            .max(1);
        for l in left.iter().take(room) {
            let line = match l.blocked {
                None => Span::styled(
                    format!("  {}  {}", human(l.size), l.path.display()),
                    Style::default().fg(t.warn),
                ),
                Some(why) => Span::styled(
                    format!("  ⊘ {}  ({why})", l.path.display()),
                    Style::default().fg(t.faint),
                ),
            };
            lines.push(Line::from(line));
        }
        if left.len() > room {
            lines.push(Line::from(Span::styled(
                format!("  … and {} more (all listed in the plan)", left.len() - room),
                Style::default().fg(t.faint),
            )));
        }
        if a.needs_root {
            lines.push(Line::from(Span::styled(
                "  Some files are root-owned — sudo asks for your password outside the TUI.",
                Style::default().fg(t.muted),
            )));
        }
    }
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(block),
        area,
    );
}
