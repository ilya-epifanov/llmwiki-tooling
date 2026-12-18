use std::ops::Range;

use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};

use crate::markdown_document::{MarkdownDocument, RegionKind};
use crate::page::PageId;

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
    /// The matched prose, with a soft line break read as one space.
    pub text: String,
    /// Source the mention covers, including any line break inside it.
    pub byte_range: Range<usize>,
}

impl BareMention {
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

    /// Find all bare mentions in a document's prose. A mention may span a
    /// soft line break.
    pub fn find_bare_mentions(
        &self,
        document: &MarkdownDocument,
        self_page: Option<&PageId>,
    ) -> Vec<BareMention> {
        let source = document.source();
        let mut mentions = Vec::new();

        for run in document.text_runs() {
            if run.kind != RegionKind::Prose {
                continue;
            }

            for mat in self.automaton.find_iter(run.text()) {
                let page = &self.pages[mat.pattern().as_usize()];

                if Some(page) == self_page {
                    continue;
                }

                let byte_range = run.source_range(mat.range());
                let (abs_start, abs_end) = (byte_range.start, byte_range.end);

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

                mentions.push(BareMention {
                    page: page.clone(),
                    text: run.text()[mat.range()].to_owned(),
                    byte_range,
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

    fn mentions(matcher: &AutolinkMatcher, source: &str, self_page: &str) -> Vec<BareMention> {
        matcher.find_bare_mentions(
            &MarkdownDocument::new(source.to_owned()),
            Some(&PageId::from(self_page)),
        )
    }

    #[test]
    fn finds_bare_mention() {
        let source = "Use GRPO for training.";
        let matcher = make_matcher(&["GRPO"]);
        let mentions = mentions(&matcher, source, "other");
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].page.as_str(), "grpo");
    }

    #[test]
    fn skips_self_page() {
        let source = "GRPO is great.";
        let matcher = make_matcher(&["GRPO"]);
        let mentions = mentions(&matcher, source, "GRPO");
        assert!(mentions.is_empty());
    }

    #[test]
    fn skips_compound_terms_suffix() {
        let source = "GRPO-based approach";
        let matcher = make_matcher(&["GRPO"]);
        let mentions = mentions(&matcher, source, "other");
        assert!(mentions.is_empty());
    }

    #[test]
    fn skips_compound_terms_prefix() {
        let source = "SA-SFT and Mix-CPT are methods";
        let matcher = make_matcher(&["SFT", "CPT"]);
        let mentions = mentions(&matcher, source, "other");
        assert!(mentions.is_empty());
    }

    #[test]
    fn skips_word_boundary_violations() {
        let source = "xGRPO and GRPOx";
        let matcher = make_matcher(&["GRPO"]);
        let mentions = mentions(&matcher, source, "other");
        assert!(mentions.is_empty());
    }

    #[test]
    fn finds_multiple_concepts() {
        let source = "DPO and GRPO are methods.";
        let matcher = make_matcher(&["DPO", "GRPO"]);
        let mentions = mentions(&matcher, source, "other");
        assert_eq!(mentions.len(), 2);
    }

    #[test]
    fn skips_headings_code_and_links() {
        let source = "# GRPO\n\n`GRPO` and [GRPO](x.md) and [[GRPO]]\n\n    GRPO\n";
        let matcher = make_matcher(&["GRPO"]);
        assert!(mentions(&matcher, source, "other").is_empty());
    }

    #[test]
    fn matches_a_name_split_by_a_soft_line_break() {
        let source = "> We use a named\n> env here.\n";
        let matcher = make_alias_matcher(&[("named env", "named-environment")]);
        let found = mentions(&matcher, source, "other");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "named env");
        assert_eq!(&source[found[0].byte_range.clone()], "named\n> env");
    }

    #[test]
    fn does_not_match_across_a_hard_break_or_emphasis() {
        let matcher = make_alias_matcher(&[("named env", "named-environment")]);
        assert!(mentions(&matcher, "named  \nenv\n", "other").is_empty());
        assert!(mentions(&matcher, "named *env*\n", "other").is_empty());
    }

    #[test]
    fn allows_concept_followed_by_punctuation() {
        let source = "Use GRPO, DPO.";
        let matcher = make_matcher(&["GRPO", "DPO"]);
        let mentions = mentions(&matcher, source, "other");
        assert_eq!(mentions.len(), 2);
    }

    #[test]
    fn case_insensitive_matching() {
        let source = "Use grpo for training.";
        let matcher = make_matcher(&["GRPO"]);
        let mentions = mentions(&matcher, source, "other");
        assert_eq!(mentions.len(), 1);
    }

    #[test]
    fn alias_mention_targets_its_page() {
        let source = "Each named env is isolated.";
        let matcher = make_alias_matcher(&[("named env", "named-environment")]);
        let mentions = mentions(&matcher, source, "other");
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].page.as_str(), "named-environment");
        assert_eq!(mentions[0].text, "named env");
    }

    #[test]
    fn skips_alias_mention_on_its_own_page() {
        let source = "A named env is isolated.";
        let matcher = make_alias_matcher(&[("named env", "named-environment")]);
        let mentions = mentions(&matcher, source, "named-environment");
        assert!(mentions.is_empty());
    }

    #[test]
    fn link_range_covers_unresolved_brackets() {
        let source = "A [GRPO] and [GRPO][] and [GRPO run] and GRPO.";
        let matcher = make_matcher(&["GRPO"]);
        let document = MarkdownDocument::new(source.to_owned());
        let unresolved = document.unresolved_references();
        let replaced = matcher
            .find_bare_mentions(&document, Some(&PageId::from("other")))
            .iter()
            .map(|mention| &source[mention.link_range(source, unresolved)])
            .collect::<Vec<_>>();
        assert_eq!(replaced, ["[GRPO]", "[GRPO][]", "GRPO", "GRPO"]);
    }
}
