use super::*;

pub(super) fn context_lines(
    language: Language,
    projection: Option<&SessionProjection>,
    bar_width: usize,
) -> Vec<Line<'static>> {
    let Some(projection) = projection else {
        return vec![Line::from(Span::styled(
            language.text("tui.contextUnavailable"),
            Style::default().fg(Color::DarkGray),
        ))];
    };
    let mut lines = Vec::new();
    if let Some(usage) = projection.context_usage.as_ref() {
        lines.push(Line::from(vec![
            Span::styled(
                language.text("tui.contextPrefix"),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::raw(format!(
                "{} / {} Token · {}",
                format_number(used_tokens(usage)),
                format_number(display_window(usage)),
                percent_label(usage),
            )),
        ]));
        lines.push(context_usage_bar(usage, bar_width));
        lines.push(context_usage_legend(language, usage));
    } else {
        lines.push(Line::from(Span::styled(
            language.text("tui.contextUnavailable"),
            Style::default().fg(Color::DarkGray),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            language.text("tui.cacheHitTitle"),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(cache_detail_label(language, &projection.token_usage)),
    ]));
    let (detail, ratio) = last_request_cache_summary(language, projection.context_usage.as_ref());
    lines.push(Line::from(vec![
        Span::styled(
            language.text("tui.lastRequestCacheTitle"),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::raw(detail),
    ]));
    lines.push(cache_bar(ratio, bar_width));

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        language.text("tui.requestTitle"),
        Style::default().add_modifier(Modifier::BOLD),
    )));
    let Some(receipt) = current_context_receipt(projection) else {
        lines.push(Line::from(Span::styled(
            "N/A",
            Style::default().fg(Color::DarkGray),
        )));
        return lines;
    };
    let metrics = context_partition_metrics(receipt);
    for ((kind, label), metric) in CONTEXT_PARTITIONS.iter().zip(metrics) {
        let label = language.text(label);
        let token_label = partition_token_label(metric);
        lines.push(Line::from(vec![
            Span::styled("▪ ", Style::default().fg(partition_color(kind))),
            Span::raw(language.format(
                "tui.partitionMetric",
                &[format!("{}", label), format!("{}", metric.item_count)],
            )),
            if metric.estimated_input_tokens.is_some() {
                Span::raw(token_label)
            } else {
                Span::styled(token_label, Style::default().fg(Color::DarkGray))
            },
        ]));
    }
    lines
}

fn context_usage_bar(usage: &ContextUsageProjection, width: usize) -> Line<'static> {
    let Some((input_width, output_width, free_width)) = segment_widths(usage, width) else {
        return Line::from(Span::styled("N/A", Style::default().fg(Color::DarkGray)));
    };
    Line::from(vec![
        Span::styled("█".repeat(input_width), Style::default().fg(Color::Green)),
        Span::styled("█".repeat(output_width), Style::default().fg(Color::Yellow)),
        Span::styled("░".repeat(free_width), Style::default().fg(Color::DarkGray)),
    ])
}

fn context_usage_legend(language: Language, usage: &ContextUsageProjection) -> Line<'static> {
    let free = display_window(usage).saturating_sub(used_tokens(usage));
    Line::from(vec![
        Span::styled(
            language.text("tui.usageInput"),
            Style::default().fg(Color::Green),
        ),
        Span::raw(format_number(usage.input_tokens)),
        Span::styled(
            language.text("tui.usageOutput"),
            Style::default().fg(Color::Yellow),
        ),
        Span::raw(format_number(usage.output_tokens)),
        Span::styled(
            language.text("tui.usageFree"),
            Style::default().fg(Color::DarkGray),
        ),
        Span::raw(format_number(free)),
    ])
}

fn cache_bar(cache_hit_ratio: Option<f64>, width: usize) -> Line<'static> {
    let Some(cache_hit_ratio) = cache_hit_ratio else {
        return Line::from(Span::styled("N/A", Style::default().fg(Color::DarkGray)));
    };
    let hit_width = (cache_hit_ratio * width as f64).round() as usize;
    let hit_width = hit_width.min(width);
    let miss_width = width.saturating_sub(hit_width);
    Line::from(vec![
        Span::styled("█".repeat(hit_width), Style::default().fg(Color::Green)),
        Span::styled("█".repeat(miss_width), Style::default().fg(Color::Yellow)),
    ])
}

fn display_window(usage: &ContextUsageProjection) -> u64 {
    usage
        .context_target_tokens
        .unwrap_or(usage.context_window_tokens)
}

fn used_tokens(usage: &ContextUsageProjection) -> u64 {
    usage.input_tokens.saturating_add(usage.output_tokens)
}

fn segment_widths(usage: &ContextUsageProjection, width: usize) -> Option<(usize, usize, usize)> {
    let target = display_window(usage);
    if target == 0 {
        return None;
    }
    // Over target, scale the bar to all used tokens so output is still visible.
    let used = used_tokens(usage);
    let span = target.max(used);
    let input_width = scaled_width(usage.input_tokens, span, width);
    let used_width = scaled_width(used, span, width);
    Some((input_width, used_width - input_width, width - used_width))
}

fn scaled_width(value: u64, total: u64, width: usize) -> usize {
    if total == 0 || width == 0 {
        return 0;
    }
    let numerator = u128::from(value)
        .saturating_mul(width as u128)
        .saturating_add(u128::from(total / 2));
    usize::try_from(numerator / u128::from(total)).unwrap_or(width)
}

fn current_context_receipt(
    projection: &SessionProjection,
) -> Option<&ContextCompositionProjection> {
    if let Some(usage) = projection.context_usage.as_ref() {
        return projection
            .context_compositions
            .iter()
            .rev()
            .find(|receipt| {
                receipt.purpose == "agent"
                    && receipt.provider_request_id == usage.provider_request_id
            });
    }
    projection
        .context_compositions
        .iter()
        .rev()
        .find(|receipt| receipt.purpose == "agent")
}

fn context_partition_metrics(
    receipt: &ContextCompositionProjection,
) -> [ContextPartitionMetric; 7] {
    let mut metrics = [ContextPartitionMetric::default(); 7];
    for partition in &receipt.partitions {
        if let Some(index) = partition_index(&partition.kind) {
            metrics[index] = ContextPartitionMetric {
                item_count: partition.item_count,
                estimated_input_tokens: (partition.token_source.as_deref()
                    == Some("sessionEstimated"))
                .then_some(partition.estimated_input_tokens)
                .flatten(),
            };
        }
    }
    metrics
}

fn partition_token_label(metric: ContextPartitionMetric) -> String {
    metric
        .estimated_input_tokens
        .map(|tokens| format!("≈{} Token", format_number(tokens)))
        .unwrap_or_else(|| "N/A Token".to_string())
}

fn partition_index(kind: &str) -> Option<usize> {
    CONTEXT_PARTITIONS
        .iter()
        .position(|(candidate, _)| *candidate == kind)
}

fn partition_color(label: &str) -> Color {
    match label {
        "tools" | "filesystemReferences" => Color::Yellow,
        "workspaceBindings" => Color::Blue,
        "contextProviders" | "journalMessages" => Color::Green,
        _ => Color::DarkGray,
    }
}

pub(super) fn percent_label(usage: &ContextUsageProjection) -> String {
    let target = display_window(usage);
    if target == 0 {
        return "N/A".to_string();
    }
    let used = used_tokens(usage);
    let percent = used as f64 * 100.0 / target as f64;
    if used > 0 && percent < 1.0 {
        return "<1%".to_string();
    }
    if used < target && percent > 99.0 {
        return ">99%".to_string();
    }
    if used > target && percent < 101.0 {
        return ">100%".to_string();
    }
    format!("{percent:.1}%")
}

pub(super) fn format_number(value: u64) -> String {
    let digits = value.to_string();
    let mut output = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            output.push(',');
        }
        output.push(digit);
    }
    output
}

pub(super) fn render_context_plain(
    language: Language,
    output: &mut String,
    projection: &SessionProjection,
) {
    if let Some(usage) = projection.context_usage.as_ref() {
        output.push_str(&language.format(
            "tui.contextPlain",
            &[
                format_number(used_tokens(usage)),
                format_number(display_window(usage)),
                percent_label(usage),
            ],
        ));
        output.push_str(&plain_usage_bar(usage, 40));
        output.push('\n');
    } else {
        output.push_str(language.text("tui.contextUnavailablePlain"));
    }
    output.push_str(&language.format(
        "tui.cacheHitPlain",
        &[format!(
            "{}",
            cache_detail_label(language, &projection.token_usage)
        )],
    ));
    let (detail, _) = last_request_cache_summary(language, projection.context_usage.as_ref());
    output.push_str(&language.format("tui.lastRequestCache", &[format!("{}", detail)]));
    output.push_str(language.text("tui.requestPlain"));
    if let Some(receipt) = current_context_receipt(projection) {
        let metrics = context_partition_metrics(receipt);
        for ((_, label), metric) in CONTEXT_PARTITIONS.iter().zip(metrics) {
            let label = language.text(label);
            output.push_str(&language.format(
                "tui.partitionMetricPlain",
                &[
                    format!("{}", label),
                    format!("{}", metric.item_count),
                    format!("{}", partition_token_label(metric)),
                ],
            ));
        }
    } else {
        output.push_str("  N/A\n");
    }
}

fn plain_usage_bar(usage: &ContextUsageProjection, width: usize) -> String {
    let Some((input_width, output_width, free_width)) = segment_widths(usage, width) else {
        return "[N/A]".to_string();
    };
    format!(
        "[{}{}{}]",
        "I".repeat(input_width),
        "O".repeat(output_width),
        "·".repeat(free_width),
    )
}
