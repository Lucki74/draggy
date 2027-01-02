//! Pure skill health, context-cost, and overlap diagnostics ported from `src/skills/skillDoctor.ts`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::skills::{MAX_LISTED_SKILLS, Side, Surface};

/// Above this many characters a loaded skill body takes ~2k+ tokens of context.
pub const SKILL_BODY_WARN_CHARS: usize = 8_000;
/// Minimum normalized-token Jaccard overlap for two descriptions to count as overlapping.
pub const DESCRIPTION_OVERLAP_THRESHOLD: f64 = 0.5;
/// Avoid flagging very short descriptions that happen to share one or two common words.
pub const DESCRIPTION_OVERLAP_MIN_SHARED: usize = 3;

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "when", "your", "into", "are", "you",
    "can", "use", "using", "used", "will", "about", "over", "each", "all", "any", "not", "but",
    "how", "what", "which", "who", "more", "than", "then", "also", "only", "its", "their", "them",
    "they", "have", "has", "was", "were", "been", "being", "does", "did", "done", "file", "files",
    "user", "task",
];

/// Input skill metadata accepted by [`diagnose_skills`] (mirrors JS `InstalledSkill`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorSkill {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub surface: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub model_invocable: Option<bool>,
}

impl DoctorSkill {
    fn is_enabled(&self) -> bool {
        self.enabled != Some(false)
    }

    fn is_model_invocable(&self) -> bool {
        self.model_invocable != Some(false)
    }

    fn parsed_surface(&self) -> Surface {
        match self.surface.as_deref() {
            Some("chat") => Surface::Chat,
            Some("code") => Surface::Code,
            _ => Surface::Both,
        }
    }

    fn offered_on(&self, side: Side) -> bool {
        self.is_enabled()
            && match self.parsed_surface() {
                Surface::Both => true,
                Surface::Chat => side == Side::Chat,
                Surface::Code => side == Side::Code,
            }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkillIssueKind {
    DuplicateName,
    SimilarDescription,
    EmptyDescription,
    EmptyBody,
    OversizedBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillIssue {
    pub kind: SkillIssueKind,
    pub skill_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub similarity: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillUsageEntry {
    pub count: u64,
    pub last_used_at: f64,
}

pub type SkillUsageMap = BTreeMap<String, SkillUsageEntry>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillReport {
    pub id: String,
    pub name: String,
    pub source: String,
    pub enabled: bool,
    pub model_invocable: bool,
    pub description_chars: usize,
    pub description_tokens: usize,
    pub body_chars: Option<usize>,
    pub body_tokens: Option<usize>,
    pub usage_count: Option<u64>,
    pub last_used_at: Option<f64>,
    pub issues: Vec<SkillIssue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDoctorSummary {
    pub total_skills: usize,
    pub enabled_count: usize,
    pub listed_count: usize,
    pub always_loaded_tokens: usize,
    pub over_cap_count: usize,
    pub reports: Vec<SkillReport>,
    pub issues: Vec<SkillIssue>,
}

/// Rough token estimate matching the ~4 chars/token heuristic (counting UTF-16 code units like JS `.length`).
pub fn estimate_tokens(text: &str) -> usize {
    text.encode_utf16().count().div_ceil(4)
}

fn prompt_line(skill: &DoctorSkill) -> String {
    if skill.name == skill.id {
        format!("- {}: {}", skill.id, skill.description)
    } else {
        format!("- {}: {}. {}", skill.id, skill.name, skill.description)
    }
}

fn keywords(text: &str) -> BTreeSet<String> {
    let stopwords: HashSet<&str> = STOPWORDS.iter().copied().collect();
    let lower = text.to_lowercase();
    let mut out = BTreeSet::new();
    for word in lower.split(|c: char| !c.is_alphanumeric()) {
        if word.chars().count() >= 3 && !stopwords.contains(word) {
            out.insert(word.to_owned());
        }
    }
    out
}

fn offered_together(left: &DoctorSkill, right: &DoctorSkill) -> bool {
    let (a, b) = (left.parsed_surface(), right.parsed_surface());
    a == Surface::Both || b == Surface::Both || a == b
}

fn description_overlap(left: &BTreeSet<String>, right: &BTreeSet<String>) -> (usize, f64) {
    if left.is_empty() || right.is_empty() {
        return (0, 0.0);
    }
    let shared = left.intersection(right).count();
    let union = left.len() + right.len() - shared;
    let score = if union > 0 {
        shared as f64 / union as f64
    } else {
        0.0
    };
    (shared, score)
}

/// Computes context cost, usage status, and overlap/health findings for a list of skills.
pub fn diagnose_skills(
    skills: &[DoctorSkill],
    bodies: &BTreeMap<String, String>,
    usage: &SkillUsageMap,
) -> SkillDoctorSummary {
    let enabled_count = skills.iter().filter(|s| s.is_enabled()).count();
    let chat: Vec<&DoctorSkill> = skills
        .iter()
        .filter(|s| s.offered_on(Side::Chat) && s.is_model_invocable())
        .collect();
    let code: Vec<&DoctorSkill> = skills
        .iter()
        .filter(|s| s.offered_on(Side::Code) && s.is_model_invocable())
        .collect();
    let invocable = if code.len() > chat.len() { code } else { chat };
    let listed = &invocable[..invocable.len().min(MAX_LISTED_SKILLS)];
    let over_cap_count = invocable.len().saturating_sub(MAX_LISTED_SKILLS);
    let always_loaded_chars: usize = listed
        .iter()
        .map(|s| prompt_line(s).encode_utf16().count() + 1)
        .sum();
    let always_loaded_tokens = always_loaded_chars.div_ceil(4);

    let mut issues_by_id: HashMap<&str, Vec<SkillIssue>> = HashMap::new();
    let mut name_groups: BTreeMap<String, Vec<&DoctorSkill>> = BTreeMap::new();
    let mut token_sets: HashMap<&str, BTreeSet<String>> = HashMap::new();

    for skill in skills {
        let norm_name = skill.name.trim().to_lowercase();
        if !norm_name.is_empty() && skill.is_enabled() {
            name_groups.entry(norm_name).or_default().push(skill);
        }
        if skill.description.trim().is_empty() {
            issues_by_id.entry(&skill.id).or_default().push(SkillIssue {
                kind: SkillIssueKind::EmptyDescription,
                skill_id: skill.id.clone(),
                related_id: None,
                similarity: None,
                tokens: None,
            });
        } else if skill.is_enabled() {
            token_sets.insert(&skill.id, keywords(&skill.description));
        }

        if let Some(body) = bodies.get(&skill.id) {
            if body.trim().is_empty() {
                issues_by_id.entry(&skill.id).or_default().push(SkillIssue {
                    kind: SkillIssueKind::EmptyBody,
                    skill_id: skill.id.clone(),
                    related_id: None,
                    similarity: None,
                    tokens: None,
                });
            } else if body.encode_utf16().count() > SKILL_BODY_WARN_CHARS {
                issues_by_id.entry(&skill.id).or_default().push(SkillIssue {
                    kind: SkillIssueKind::OversizedBody,
                    skill_id: skill.id.clone(),
                    related_id: None,
                    similarity: None,
                    tokens: Some(estimate_tokens(body)),
                });
            }
        }
    }

    for group in name_groups.values() {
        if group.len() < 2 {
            continue;
        }
        for skill in group {
            if let Some(other) = group
                .iter()
                .find(|cand| cand.id != skill.id && offered_together(skill, cand))
            {
                issues_by_id.entry(&skill.id).or_default().push(SkillIssue {
                    kind: SkillIssueKind::DuplicateName,
                    skill_id: skill.id.clone(),
                    related_id: Some(other.id.clone()),
                    similarity: None,
                    tokens: None,
                });
            }
        }
    }

    for i in 0..skills.len() {
        let left = &skills[i];
        let Some(left_words) = token_sets.get(left.id.as_str()) else {
            continue;
        };
        for right in &skills[i + 1..] {
            let Some(right_words) = token_sets.get(right.id.as_str()) else {
                continue;
            };
            if !offered_together(left, right) {
                continue;
            }
            let (shared, score) = description_overlap(left_words, right_words);
            if shared >= DESCRIPTION_OVERLAP_MIN_SHARED && score >= DESCRIPTION_OVERLAP_THRESHOLD {
                let similarity = (score * 100.0).round() as u32;
                issues_by_id.entry(&left.id).or_default().push(SkillIssue {
                    kind: SkillIssueKind::SimilarDescription,
                    skill_id: left.id.clone(),
                    related_id: Some(right.id.clone()),
                    similarity: Some(similarity),
                    tokens: None,
                });
                issues_by_id.entry(&right.id).or_default().push(SkillIssue {
                    kind: SkillIssueKind::SimilarDescription,
                    skill_id: right.id.clone(),
                    related_id: Some(left.id.clone()),
                    similarity: Some(similarity),
                    tokens: None,
                });
            }
        }
    }

    let mut all_issues = Vec::new();
    let mut reports: Vec<SkillReport> = skills
        .iter()
        .map(|skill| {
            let line = prompt_line(skill);
            let body_text = bodies.get(&skill.id);
            let skill_issues = issues_by_id.remove(skill.id.as_str()).unwrap_or_default();
            all_issues.extend(skill_issues.iter().cloned());
            let entry = usage.get(&skill.id);
            SkillReport {
                id: skill.id.clone(),
                name: skill.name.clone(),
                source: skill.source.clone(),
                enabled: skill.is_enabled(),
                model_invocable: skill.is_model_invocable(),
                description_chars: line.encode_utf16().count(),
                description_tokens: estimate_tokens(&line),
                body_chars: body_text.map(|b| b.encode_utf16().count()),
                body_tokens: body_text.map(|b| estimate_tokens(b)),
                usage_count: entry.map(|e| e.count),
                last_used_at: entry.map(|e| e.last_used_at),
                issues: skill_issues,
            }
        })
        .collect();

    reports.sort_by(|a, b| {
        b.issues
            .len()
            .cmp(&a.issues.len())
            .then_with(|| b.description_tokens.cmp(&a.description_tokens))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });

    SkillDoctorSummary {
        total_skills: skills.len(),
        enabled_count,
        listed_count: listed.len(),
        always_loaded_tokens,
        over_cap_count,
        reports,
        issues: all_issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(id: &str) -> DoctorSkill {
        DoctorSkill {
            id: id.to_owned(),
            name: id.to_owned(),
            description: "Helpful specialized workflow instructions.".to_owned(),
            source: "user".to_owned(),
            surface: None,
            enabled: Some(true),
            model_invocable: Some(true),
        }
    }

    #[test]
    fn estimates_tokens_at_four_chars_per_token() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
    }

    #[test]
    fn handles_empty_skill_list() {
        let summary = diagnose_skills(&[], &BTreeMap::new(), &SkillUsageMap::new());
        assert_eq!(summary.total_skills, 0);
        assert_eq!(summary.enabled_count, 0);
        assert_eq!(summary.listed_count, 0);
        assert_eq!(summary.always_loaded_tokens, 0);
        assert_eq!(summary.over_cap_count, 0);
        assert!(summary.reports.is_empty());
        assert!(summary.issues.is_empty());
    }

    #[test]
    fn counts_prompt_tokens_and_flags_over_cap() {
        let skills: Vec<DoctorSkill> = (0..MAX_LISTED_SKILLS + 3)
            .map(|i| DoctorSkill {
                description: format!("Distinct instructions number {i}."),
                ..skill(&format!("skill-{i}"))
            })
            .collect();
        let summary = diagnose_skills(&skills, &BTreeMap::new(), &SkillUsageMap::new());
        assert_eq!(summary.enabled_count, MAX_LISTED_SKILLS + 3);
        assert_eq!(summary.listed_count, MAX_LISTED_SKILLS);
        assert_eq!(summary.over_cap_count, 3);
        assert!(summary.always_loaded_tokens > 0);
    }

    #[test]
    fn detects_duplicates_and_overlaps_without_short_false_positives() {
        let skills = vec![
            DoctorSkill {
                name: "Code Review".to_owned(),
                description:
                    "Review TypeScript pull requests checking security bugs regressions formatting"
                        .to_owned(),
                ..skill("review-a")
            },
            DoctorSkill {
                name: "code review".to_owned(),
                description: "Review TypeScript pull requests checking security bugs style"
                    .to_owned(),
                ..skill("review-b")
            },
            DoctorSkill {
                name: "Notes".to_owned(),
                description: "Write notes quickly".to_owned(),
                ..skill("short-a")
            },
            DoctorSkill {
                name: "Memo".to_owned(),
                description: "Write notes clearly".to_owned(),
                ..skill("short-b")
            },
        ];
        let summary = diagnose_skills(&skills, &BTreeMap::new(), &SkillUsageMap::new());
        let a = summary.reports.iter().find(|r| r.id == "review-a").unwrap();
        assert!(
            a.issues
                .iter()
                .any(|i| i.kind == SkillIssueKind::DuplicateName)
        );
        assert!(
            a.issues
                .iter()
                .any(|i| i.kind == SkillIssueKind::SimilarDescription)
        );
        let short_a = summary.reports.iter().find(|r| r.id == "short-a").unwrap();
        assert!(short_a.issues.is_empty());
    }

    #[test]
    fn skips_skills_not_offered_together() {
        let desc = "Review TypeScript pull requests checking security bugs".to_owned();
        let skills = vec![
            DoctorSkill {
                name: "Review".to_owned(),
                description: desc.clone(),
                surface: Some("chat".to_owned()),
                ..skill("chat")
            },
            DoctorSkill {
                name: "Review".to_owned(),
                description: desc.clone(),
                surface: Some("code".to_owned()),
                ..skill("code")
            },
            DoctorSkill {
                name: "Review".to_owned(),
                description: desc,
                enabled: Some(false),
                ..skill("off")
            },
        ];
        let summary = diagnose_skills(&skills, &BTreeMap::new(), &SkillUsageMap::new());
        assert!(summary.issues.is_empty());
        assert_eq!(summary.listed_count, 1);
    }

    #[test]
    fn flags_empty_description_empty_body_and_oversized_body() {
        let skills = vec![
            DoctorSkill {
                description: "   ".to_owned(),
                ..skill("no-desc")
            },
            DoctorSkill {
                description: "Valid description here.".to_owned(),
                ..skill("empty-body")
            },
            DoctorSkill {
                description: "Another valid description.".to_owned(),
                ..skill("huge-body")
            },
        ];
        let mut bodies = BTreeMap::new();
        bodies.insert("empty-body".to_owned(), "\n  \t".to_owned());
        bodies.insert(
            "huge-body".to_owned(),
            "a".repeat(SKILL_BODY_WARN_CHARS + 40),
        );
        let summary = diagnose_skills(&skills, &bodies, &SkillUsageMap::new());
        assert_eq!(
            summary
                .reports
                .iter()
                .find(|r| r.id == "no-desc")
                .unwrap()
                .issues[0]
                .kind,
            SkillIssueKind::EmptyDescription
        );
        assert_eq!(
            summary
                .reports
                .iter()
                .find(|r| r.id == "empty-body")
                .unwrap()
                .issues[0]
                .kind,
            SkillIssueKind::EmptyBody
        );
        let huge = summary
            .reports
            .iter()
            .find(|r| r.id == "huge-body")
            .unwrap();
        assert_eq!(huge.body_chars, Some(SKILL_BODY_WARN_CHARS + 40));
        assert_eq!(
            huge.body_tokens,
            Some((SKILL_BODY_WARN_CHARS + 40).div_ceil(4))
        );
        assert_eq!(huge.issues[0].kind, SkillIssueKind::OversizedBody);
    }

    #[test]
    fn preserves_usage_counts_without_inventing_missing_usage() {
        let mut usage = SkillUsageMap::new();
        usage.insert(
            "pdf".to_owned(),
            SkillUsageEntry {
                count: 2,
                last_used_at: 2_000.0,
            },
        );
        let summary = diagnose_skills(&[skill("pdf"), skill("docx")], &BTreeMap::new(), &usage);
        assert_eq!(
            summary
                .reports
                .iter()
                .find(|r| r.id == "pdf")
                .unwrap()
                .usage_count,
            Some(2)
        );
        assert_eq!(
            summary
                .reports
                .iter()
                .find(|r| r.id == "docx")
                .unwrap()
                .usage_count,
            None
        );
    }
}
