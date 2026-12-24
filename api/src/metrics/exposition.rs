//! The Prometheus text exposition format, version 0.0.4.

use std::collections::BTreeMap;
use std::fmt::Write as _;

pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Counter,
    Gauge,
    /// With the upper bounds of its buckets, ascending, the last (infinity) left out.
    Histogram(&'static [f64]),
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Gauge => "gauge",
            Self::Histogram(_) => "histogram",
        }
    }
}

/// A metric's name, type and help text: everything but its samples.
#[derive(Debug, PartialEq)]
pub struct Metric {
    pub name: &'static str,
    pub kind: Kind,
    pub help: &'static str,
}

impl Metric {
    pub const fn counter(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            kind: Kind::Counter,
            help,
        }
    }

    pub const fn gauge(name: &'static str, help: &'static str) -> Self {
        Self {
            name,
            kind: Kind::Gauge,
            help,
        }
    }

    pub const fn histogram(
        name: &'static str,
        help: &'static str,
        buckets: &'static [f64],
    ) -> Self {
        Self {
            name,
            kind: Kind::Histogram(buckets),
            help,
        }
    }
}

/// Label names and values, sorted by name so equal sets are equal keys.
pub type Labels = BTreeMap<String, String>;

pub fn labels(pairs: &[(&str, &str)]) -> Labels {
    pairs
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect()
}

/// A histogram's totals: how many observations fell in each bucket, not counting those in
/// smaller ones, with one more bucket at the end for those above every bound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Histogram {
    pub counts: Vec<f64>,
    pub sum: f64,
}

struct Family {
    metric: &'static Metric,
    samples: BTreeMap<Labels, f64>,
    histograms: BTreeMap<Labels, Histogram>,
}

/// One scrape's metrics. A label set holds one value, so nothing can be rendered twice,
/// which Prometheus would refuse the whole scrape for.
#[derive(Default)]
pub struct Exposition {
    families: BTreeMap<&'static str, Family>,
}

impl Exposition {
    fn family(&mut self, metric: &'static Metric) -> &mut Family {
        self.families.entry(metric.name).or_insert_with(|| Family {
            metric,
            samples: BTreeMap::new(),
            histograms: BTreeMap::new(),
        })
    }

    fn samples(&mut self, metric: &'static Metric) -> &mut BTreeMap<Labels, f64> {
        &mut self.family(metric).samples
    }

    pub fn set_histogram(&mut self, metric: &'static Metric, labels: Labels, value: Histogram) {
        self.family(metric).histograms.insert(labels, value);
    }

    pub fn set(&mut self, metric: &'static Metric, labels: Labels, value: f64) {
        self.samples(metric).insert(labels, value);
    }

    pub fn add(&mut self, metric: &'static Metric, labels: Labels, value: f64) {
        *self.samples(metric).entry(labels).or_insert(0.0) += value;
    }

    /// Show a series as 0 unless it has a value: a series that only appears with its
    /// first event is one whose first event `increase()` can't see.
    pub fn zero(&mut self, metric: &'static Metric, labels: Labels) {
        self.add(metric, labels, 0.0);
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for family in self.families.values() {
            let Metric { name, kind, help } = family.metric;
            // Writing to a String can't fail.
            let _ = writeln!(out, "# HELP {name} {}", escape_help(help));
            let _ = writeln!(out, "# TYPE {name} {}", kind.as_str());
            for (labels, value) in &family.samples {
                let _ = writeln!(out, "{name}{} {value}", render_labels(labels));
            }
            if let Kind::Histogram(bounds) = kind {
                for (labels, histogram) in &family.histograms {
                    render_histogram(&mut out, name, bounds, labels, histogram);
                }
            }
        }
        out
    }
}

/// Prometheus buckets are cumulative: each counts everything up to its bound.
fn render_histogram(
    out: &mut String,
    name: &str,
    bounds: &[f64],
    labels: &Labels,
    histogram: &Histogram,
) {
    let bounds = bounds.iter().map(f64::to_string).chain(["+Inf".to_owned()]);
    let mut total = 0.0;
    for (bound, count) in bounds.zip(&histogram.counts) {
        total += count;
        let mut labels = labels.clone();
        labels.insert("le".to_owned(), bound);
        let _ = writeln!(out, "{name}_bucket{} {total}", render_labels(&labels));
    }
    let labels = render_labels(labels);
    let _ = writeln!(out, "{name}_sum{labels} {}", histogram.sum);
    let _ = writeln!(out, "{name}_count{labels} {total}");
}

fn render_labels(labels: &Labels) -> String {
    if labels.is_empty() {
        return String::new();
    }
    let pairs = Vec::from_iter(
        labels
            .iter()
            .map(|(name, value)| format!("{name}=\"{}\"", escape_label(value))),
    );
    format!("{{{}}}", pairs.join(","))
}

fn escape_help(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n")
}

fn escape_label(value: &str) -> String {
    escape_help(value).replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    static REQUESTS: Metric = Metric::counter("t_requests_total", "Requests.");
    static PEOPLE: Metric = Metric::gauge("t_people", "People,\nnow.");

    #[test]
    fn renders_families_in_name_order_with_help_and_type() {
        let mut out = Exposition::default();
        out.add(&REQUESTS, labels(&[("b", "2"), ("a", "1")]), 1.0);
        out.add(&REQUESTS, labels(&[("a", "1"), ("b", "2")]), 2.5);
        out.set(&PEOPLE, Labels::new(), 7.0);
        assert_eq!(
            out.render(),
            "# HELP t_people People,\\nnow.\n\
             # TYPE t_people gauge\n\
             t_people 7\n\
             # HELP t_requests_total Requests.\n\
             # TYPE t_requests_total counter\n\
             t_requests_total{a=\"1\",b=\"2\"} 3.5\n"
        );
    }

    #[test]
    fn a_zero_never_replaces_a_value() {
        let mut out = Exposition::default();
        out.set(&PEOPLE, Labels::new(), 7.0);
        out.zero(&PEOPLE, Labels::new());
        out.zero(&PEOPLE, labels(&[("unit", "x")]));
        let text = out.render();
        assert!(text.contains("t_people 7\n"), "{text}");
        assert!(text.contains("t_people{unit=\"x\"} 0\n"), "{text}");
    }

    #[test]
    fn label_values_are_escaped() {
        let mut out = Exposition::default();
        out.set(&PEOPLE, labels(&[("name", "a\\b \"c\"\nd")]), 1.0);
        assert!(
            out.render()
                .contains("t_people{name=\"a\\\\b \\\"c\\\"\\nd\"} 1\n"),
            "{}",
            out.render()
        );
    }

    #[test]
    fn histogram_buckets_are_cumulative() {
        static TIMES: Metric = Metric::histogram("t_seconds", "Times.", &[0.5, 1.0]);
        let mut out = Exposition::default();
        let value = Histogram {
            counts: vec![2.0, 0.0, 1.0],
            sum: 3.25,
        };
        out.set_histogram(&TIMES, labels(&[("op", "a")]), value);
        assert_eq!(
            out.render(),
            "# HELP t_seconds Times.\n\
             # TYPE t_seconds histogram\n\
             t_seconds_bucket{le=\"0.5\",op=\"a\"} 2\n\
             t_seconds_bucket{le=\"1\",op=\"a\"} 2\n\
             t_seconds_bucket{le=\"+Inf\",op=\"a\"} 3\n\
             t_seconds_sum{op=\"a\"} 3.25\n\
             t_seconds_count{op=\"a\"} 3\n"
        );
    }
}
