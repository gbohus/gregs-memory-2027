//! Whole-message screening for fictional intake, before any text reaches storage.
//! A partial sentence can reverse a decision. Skip it rather than redacting
//! individual words. These examples cannot establish that arbitrary text is safe.
use regex::{RegexSet, RegexSetBuilder};
use std::sync::LazyLock;

pub(super) fn permitted(text: &str) -> bool {
    // A bool keeps the message, matching fragments and diagnostic details
    // out of receipt records. Use the same byte limit as Store::capture.
    if text.len() > 8_000 || text.trim().is_empty() {
        return false;
    }
    static EXCLUDED: LazyLock<RegexSet> = LazyLock::new(|| {
        RegexSetBuilder::new([
            // Allow ordinary tabs, LF, CRLF and emoji joined with U+200D.
            r"[\p{Cc}--[\t\r\n]]|\r(?:[^\n]|\z)|[\p{Cf}--[\u{200D}]]",
            r"(?:\A|[\p{L}\p{N}])\u{200D}|\u{200D}(?:\z|[^\p{Extended_Pictographic}])",
            // Credential fields in prose, environment settings, JSON and URLs.
            concat!(
                r"\b(?:[a-z0-9_.-]+[_-])?(?:(?:pg|db)?password|passphrase|passwd|pwd|secret|token|",
                r"(?:api|private|access|secret|signing)[\s_-]?key|",
                r"(?:api|access|refresh|o?auth|session)[\s_-]?token|",
                r#"client[\s_-]?secret|credentials?)["']?\s*(?:[:=：＝]|\bis\s+\S)"#,
            ),
            r#"\b(?:auth|authorization|cookie|set-cookie|x-api-key)["']?\s*[:=]"#,
            // "basic overview" and "basic authentication" are ordinary prose.
            // The header check above also covers short Basic credentials.
            r"(?m)^\s*bearer\s+\S+|\bbearer\s+(?:[a-z0-9._~+/=-]{16,}|[a-z]*[0-9._~+/=-]\S+)",
            r"\bbasic\s+(?:[a-z0-9+/]{8,}=|[a-z0-9+/]{16,})",
            r"-----\s*begin [a-z0-9 -]*private key",
            r#"\b[a-z][a-z0-9+.-]*://[^\s/@:]+:[^\s/@]+@"#,
            r"\b(?:sk-|gh[pousr]_|github_pat_|xox[abprs]-)[a-z0-9_-]{8,}",
            // Pasted internal wrappers can also appear inside visible text.
            r"(?m)^\s*#+\s*agents\.md\s+instructions\b|<\|(?:channel|start|assistant)\|>",
            concat!(
                r"<\s*/?\s*(?:environment[_-]context|app[_-]context|developer(?:[_-]instructions)?|",
                r"instructions|system|reasoning|analysis|think|tool(?:[_-](?:call|output|result))?|",
                r"function[_-]call(?:[_-]output)?|response[_-]annotations|user[_-]instructions|",
                r"model[_-]editable[_-]context)\b",
            ),
            concat!(
                r#""(?:type|role)"\s*:\s*"(?:reasoning|system|developer|tool|tool_call|tool_result|"#,
                r#"function_call(?:_output)?|input_(?:image|file)|attachment)""#,
            ),
            // Binary content, image placeholders and attachment references.
            r"data:\s*(?:image/|[^,\s]*;base64,)|-----begin attachment",
            r"\B[\[<]\s*/?\s*(?:attachments?|file|image|imagedisplayed|input_image|input_file)\b",
            r"!\[[^\]\n]*\]\(|\b(?:project-file|library-file|attachment):\s*\S",
        ])
        .case_insensitive(true)
        .build()
        .expect("valid fictional intake filters")
    });
    !EXCLUDED.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::permitted;

    #[test]
    fn accepts_ordinary_prose_code_and_unicode() {
        for text in [
            "Could we try Cedar for memory? I’m still comparing engines.",
            "I chose FernDB as the database for Project Atlas.",
            "How should we store a password? Compare API keys with OAuth.",
            "Can you explain how the Authorization header works?",
            "How should I configure basic authentication?",
            "How does bearer authentication work?",
            "Please give a basic overview of how to read AGENTS.md.",
            "Can a Vec<File> cross threads?",
            "let keys: Vec<String> = vec![];\r\n\t// résumé 👩🏽‍💻",
            "오늘도 고마워요! 🏳️‍🌈",
        ] {
            assert!(permitted(text));
        }
    }

    #[test]
    fn rejects_the_entire_message_if_a_passage_looks_private() {
        for fragment in [
            "DB_PASSWORD=fiction",
            "PGPASSWORD=example",
            "oauthToken=example",
            "X-Auth-Token: example",
            "My passphrase is fictional",
            r#"{"apiKey": "example"}"#,
            "access_token=fiction",
            "Client secret: fictional",
            "Authorization: Basic demo",
            "Basic fictionalExample==",
            "Bearer fictional.example",
            "Set-Cookie: lab=example",
            "-----BEGIN EXAMPLE PRIVATE KEY-----",
            "postgresql://riley:fiction@db.invalid",
            "sk-fictional-example",
        ] {
            assert!(!permitted(&format!(
                "I chose Cedar.\n{fragment}\nI chose Rust."
            )));
        }
    }

    #[test]
    fn skips_hidden_context_tools_and_attachments() {
        for text in [
            "# AGENTS.md instructions for /demo/Atlas",
            "<environment_context>demo</environment_context>",
            "<DEVELOPER_INSTRUCTIONS>",
            "visible\n<analysis>hidden</analysis>",
            "<tool_result>demo</tool_result>",
            r#"{"type":"function_call_output","output":"demo"}"#,
            "data:image/png;base64,example",
            "data:application/pdf;base64,example",
            "See [attachment: exhibit]",
            "ATTACHMENT: example",
            "<<ImageDisplayed>>",
            "![excerpt](library-file:example)",
        ] {
            assert!(!permitted(text));
        }
    }

    #[test]
    fn rejects_empty_oversized_and_obscured_inputs() {
        assert!(permitted(&"é".repeat(4_000)));
        assert!(!permitted(&"é".repeat(4_001)));
        for text in [
            "",
            " \t\n",
            "x\0y",
            "one\rtwo",
            "one\u{1b}[0m",
            "pa\u{200b}ssword",
            "api\u{200d}key",
            "key\u{202e}demo",
            "value\u{2066}x",
        ] {
            assert!(!permitted(text));
        }
    }
}
