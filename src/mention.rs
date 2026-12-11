use std::ops::Range;

use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};

use crate::markdown_document::{ClassifiedRange, RangeKind};
use crate::page::PageId;
use crate::splice;

/// A phrase that auto-links to a page: its filename stem or one of its `aliases:`.
#[derive(Debug)]
pub struct AutolinkTerm {
    pub phrase: PageId,
    pub page: PageId,
}

/// A bare mention of an autolink phrase found in prose that should be a link.
#[derive(Debug)]
pub struct BareMention {
    /// Page the matched phrase links to.
    pub page: PageId,
    pub byte_range: Range<usize>,
    pub line: usize,
    pub col: usize,
}

impl BareMention {
    /// The matched prose, exactly as written in `source`.
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.byte_range.clone()]
    }

    /// Source range a link for this mention replaces. This is the mention
    /// itself, or the whole `[mention]` / `[mention][]` when the author already
    /// bracketed it as a reference that has no definition.
    pub fn link_range(&self, source: &str, unresolved_references: &[Range<usize>]) -> Range<usize> {
        unresolved_references
            .iter()
            .find(|span| {
                span.start + 1 == self.byte_range.start
                    && matches!(source.get(self.byte_range.end..span.end), Some("]" | "][]"))
            })
            .unwrap_or(&self.byte_range)
            .clone()
    }
}

/// Efficient multi-pattern matcher for autolink phrases.
pub struct AutolinkMatcher {
    automaton: AhoCorasick,
    /// Target page for each pattern, indexed by pattern id.
    pages: Vec<PageId>,
}

impl AutolinkMatcher {
    pub fn new(terms: Vec<AutolinkTerm>) -> Self {
        // Phrases are PageIds, normalized to ASCII lowercase.
        let automaton = AhoCorasickBuilder::new()
            .match_kind(MatchKind::LeftmostLongest)
            .ascii_case_insensitive(true)
            .build(terms.iter().map(|term| term.phrase.as_str()))
            .expect("autolink phrases are valid patterns");
        Self {
            automaton,
            pages: terms.into_iter().map(|term| term.page).collect(),
        }
    }

    /// Find all bare mentions in a page's prose ranges.
    pub fn find_bare_mentions(
        &self,
        source: &str,
        classified_ranges: &[ClassifiedRange],
        self_page: &PageId,
    ) -> Vec<BareMention> {
        let line_offsets = splice::compute_line_offsets(source);
        let mut mentions = Vec::new();

        for cr in classified_ranges {
            if cr.kind != RangeKind::Prose {
                continue;
            }

            let slice = &source[cr.byte_range.clone()];

            for mat in self.automaton.find_iter(slice) {
                let page = &self.pages[mat.pattern().as_usize()];

                if page == self_page {
                    continue;
                }

                let abs_start = cr.byte_range.start + mat.start();
                let abs_end = cr.byte_range.start + mat.end();

                // Word boundary checks use byte indexing on ASCII-only characters.
                // Safe because aho-corasick returns byte-aligned positions and we
                // only inspect ASCII punctuation/alphanumeric at those boundaries.
                if abs_start > 0 {
                    let prev = source.as_bytes()[abs_start - 1];
                    if prev.is_ascii_alphanumeric() || prev == b'_' {
                        continue;
                    }
                    if prev == b'-' && abs_start >= 2 {
                        let before_dash = source.as_bytes()[abs_start - 2];
                        if before_dash.is_ascii_alphanumeric() {
                            continue;
                        }
                    }
                }

                if abs_end < source.len() {
                    let next = source.as_bytes()[abs_end];
                    if next.is_ascii_alphanumeric() || next == b'_' {
                        continue;
                    }
                    if next == b'-' && abs_end + 1 < source.len() {
                        let after_dash = source.as_bytes()[abs_end + 1];
                        if after_dash.is_ascii_alphanumeric() {
                            continue;
                        }
                    }
                }

                let line_0 = splice::offset_to_line(&line_offsets, abs_start);
                let col = abs_start - line_offsets[line_0];
                mentions.push(BareMention {
                    page: page.clone(),
                    byte_range: abs_start..abs_end,
                    line: line_0 + 1,
                    col: col + 1,
                });
            }
        }

        mentions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_matcher(names: &[&str]) -> AutolinkMatcher {
        make_alias_matcher(&names.iter().map(|&n| (n, n)).collect::<Vec<_>>())
    }

    /// Matcher from `(phrase, page)` pairs.
    fn make_alias_matcher(terms: &[(&str, &str)]) -> AutolinkMatcher {
        AutolinkMatcher::new(
            terms
                .iter()
                .map(|&(phrase, page)| AutolinkTerm {
                    phrase: PageId::from(phrase),
                    page: PageId::from(page),
                })
                .collect(),
        )
    }

    fn prose_range(start: usize, end: usize) -> ClassifiedRange {
        ClassifiedRange {
            kind: RangeKind::Prose,
            byte_range: start..end,
        }
    }

    #[test]
    fn finds_bare_mention() {
        let source = "Use GRPO for training.";
        let matcher = make_matcher(&["GRPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].page.as_str(), "grpo");
    }

    #[test]
    fn skips_self_page() {
        let source = "GRPO is great.";
        let matcher = make_matcher(&["GRPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("GRPO"));
        assert!(mentions.is_empty());
    }

    #[test]
    fn skips_compound_terms_suffix() {
        let source = "GRPO-based approach";
        let matcher = make_matcher(&["GRPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert!(mentions.is_empty());
    }

    #[test]
    fn skips_compound_terms_prefix() {
        let source = "SA-SFT and Mix-CPT are methods";
        let matcher = make_matcher(&["SFT", "CPT"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert!(mentions.is_empty());
    }

    #[test]
    fn skips_word_boundary_violations() {
        let source = "xGRPO and GRPOx";
        let matcher = make_matcher(&["GRPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert!(mentions.is_empty());
    }

    #[test]
    fn finds_multiple_concepts() {
        let source = "DPO and GRPO are methods.";
        let matcher = make_matcher(&["DPO", "GRPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert_eq!(mentions.len(), 2);
    }

    #[test]
    fn skips_non_prose_ranges() {
        let source = "GRPO in heading";
        let ranges = vec![ClassifiedRange {
            kind: RangeKind::Heading,
            byte_range: 0..source.len(),
        }];
        let matcher = make_matcher(&["GRPO"]);
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert!(mentions.is_empty());
    }

    #[test]
    fn reports_correct_line_col() {
        let source = "line one\nGRPO here";
        let matcher = make_matcher(&["GRPO"]);
        let ranges = vec![prose_range(9, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].line, 2);
        assert_eq!(mentions[0].col, 1);
    }

    #[test]
    fn allows_concept_followed_by_punctuation() {
        let source = "Use GRPO, DPO.";
        let matcher = make_matcher(&["GRPO", "DPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert_eq!(mentions.len(), 2);
    }

    #[test]
    fn case_insensitive_matching() {
        let source = "Use grpo for training.";
        let matcher = make_matcher(&["GRPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert_eq!(mentions.len(), 1);
    }

    #[test]
    fn alias_mention_targets_its_page() {
        let source = "Each named env is isolated.";
        let matcher = make_alias_matcher(&[("named env", "named-environment")]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions = matcher.find_bare_mentions(source, &ranges, &PageId::from("other"));
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].page.as_str(), "named-environment");
        assert_eq!(mentions[0].text(source), "named env");
    }

    #[test]
    fn skips_alias_mention_on_its_own_page() {
        let source = "A named env is isolated.";
        let matcher = make_alias_matcher(&[("named env", "named-environment")]);
        let ranges = vec![prose_range(0, source.len())];
        let mentions =
            matcher.find_bare_mentions(source, &ranges, &PageId::from("named-environment"));
        assert!(mentions.is_empty());
    }

    #[test]
    fn link_range_covers_unresolved_brackets() {
        let source = "A [GRPO] and [GRPO][] and [GRPO run] and GRPO.";
        let matcher = make_matcher(&["GRPO"]);
        let ranges = vec![prose_range(0, source.len())];
        let unresolved = [2..8, 13..21, 26..36];
        let replaced = matcher
            .find_bare_mentions(source, &ranges, &PageId::from("other"))
            .iter()
            .map(|mention| &source[mention.link_range(source, &unresolved)])
            .collect::<Vec<_>>();
        assert_eq!(replaced, ["[GRPO]", "[GRPO][]", "GRPO", "GRPO"]);
    }
}
