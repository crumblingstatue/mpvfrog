//! The mpvfrog playlist
//!
//! It's a playlist format that supports custom mpvfrog shenanigans, like
//! mixing two tracks.
//!
//! It is a line based format where each line is a directive.
//!
//! The first word declares the kind of directive, and the rest of the line depends on that.
//! For example, a line beginning with `root` declares the root path from
//! where songs are loaded from.
//!

/// A parsed playlist
#[derive(Default, Debug, PartialEq)]
pub struct PlaylistDecl {
    /// Optional title of the playlist
    pub title: Option<String>,
    /// Optional root path from where songs are loaded from.
    ///
    /// If `None`, songs are loaded relative to the path of the playlist file
    pub root: Option<String>,
    /// A list of playlist entries
    pub entries: Vec<PlaylistEntry>,
}

/// A parsed playlist entry
#[derive(Debug, PartialEq)]
pub struct PlaylistEntry {
    /// Optional title of the entry.
    ///
    /// If `None`, a title will be generated based on the play command
    pub title: Option<String>,
    /// Describes how to play this entry
    pub play: PlayCmd,
}

/// How to play a playlist entry
#[derive(Debug, PartialEq)]
pub enum PlayCmd {
    /// Play a single song
    Play(String),
    /// Mix two songs together
    Mix2(String, String),
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("Missing directive")]
    MissingDirective,
    #[error("Unknown directive '{0}'")]
    UnknownDirective(String),
    #[error("Unknown function '{0}'")]
    UnknownFun(String),
    #[error("Unterminated string literal")]
    UnterminatedString,
    #[error("Missing play command")]
    MissingPlayCmd,
}

impl PlaylistDecl {
    pub fn parse(src: &str) -> Result<Self, ParseError> {
        let mut decl = Self::default();

        for line in src.lines() {
            // First, we trim the line to ignore any excess whitespace
            let line = line.trim();
            // We ignore empty lines, and comment lines, which are lines starting with `#`
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            process_directive_line(line, &mut decl)?;
        }

        Ok(decl)
    }
}

/// Processes a directive line, mutating `decl` based on it
fn process_directive_line(line: &str, decl: &mut PlaylistDecl) -> Result<(), ParseError> {
    let Some((directive, rest)) = line.split_once(|c: char| c.is_whitespace()) else {
        return Err(ParseError::MissingDirective);
    };
    match directive {
        "title" => {
            let title = parse_quote_string(rest)?;
            decl.title = Some(unescape_quote_string(title));
        }
        "root" => {
            let root = parse_quote_string(rest)?;
            decl.root = Some(unescape_quote_string(root));
        }
        "en" => {
            let entry = parse_entry(rest)?;
            decl.entries.push(entry);
        }
        _ => return Err(ParseError::UnknownDirective(directive.to_string())),
    }
    Ok(())
}

fn parse_quote_string(src: &str) -> Result<&str, ParseError> {
    enum Status {
        Init,
        Inside,
        Skip,
    }
    let mut status = Status::Init;
    let mut start = 0;
    for (i, byte) in src.bytes().enumerate() {
        match status {
            Status::Init => {
                if byte == b'"' {
                    start = i + 1;
                    status = Status::Inside;
                }
            }
            Status::Inside => {
                match byte {
                    b'"' => {
                        return Ok(&src[start..i]);
                    }
                    b'\\' => {
                        // Just skip the next character
                        status = Status::Skip;
                    }
                    _ => {}
                }
            }
            Status::Skip => {
                status = Status::Inside;
            }
        }
    }
    Err(ParseError::UnterminatedString)
}

#[test]
fn test_parse_quote_string() {
    assert_eq!(
        parse_quote_string(r#" "Hello, I am a quote string" "#).unwrap(),
        "Hello, I am a quote string"
    );
    assert_eq!(
        parse_quote_string(r#" "Hello, \"I\" have escapes" "#).unwrap(),
        r#"Hello, \"I\" have escapes"#
    );
}

fn unescape_quote_string(src: &str) -> String {
    let mut chunk = src;
    let mut out = String::new();
    while let Some(backslash) = chunk.find('\\') {
        out.push_str(&chunk[..backslash]);
        chunk = &chunk[backslash + 1..];
    }
    out.push_str(chunk);
    out
}

#[test]
fn test_unescape_quote_string() {
    assert_eq!(
        unescape_quote_string(r#"Hello \"World\""#),
        r#"Hello "World""#
    );
    assert_eq!(
        unescape_quote_string(r#"\"Hello\" World"#),
        r#""Hello" World"#
    );
}

fn parse_entry(src: &str) -> Result<PlaylistEntry, ParseError> {
    let mut title = None;
    let mut play_cmd = None;
    let mut fun_parser = FunParser::new(src);
    while let Some(result) = fun_parser.next_fun() {
        let Fun { name, mut args } = result?;
        match name {
            "title" => title = Some(std::mem::take(&mut args[0])),
            "play" => play_cmd = Some(PlayCmd::Play(std::mem::take(&mut args[0]))),
            "mix2" => {
                play_cmd = Some(PlayCmd::Mix2(
                    std::mem::take(&mut args[0]),
                    std::mem::take(&mut args[1]),
                ))
            }
            _ => return Err(ParseError::UnknownFun(name.to_string())),
        }
    }
    Ok(PlaylistEntry {
        title,
        play: play_cmd.ok_or(ParseError::MissingPlayCmd)?,
    })
}

struct FunParser<'s> {
    src: &'s str,
}

impl<'s> FunParser<'s> {
    fn new(src: &'s str) -> Self {
        Self { src }
    }
    fn next_fun(&mut self) -> Option<Result<Fun<'s>, ParseError>> {
        // This is fine because we don't support nested function calls
        let open_paren = self.src.find('(')?;
        let close_paren = self.src.find(')')?;
        let inside = &self.src[open_paren..close_paren];
        let ret = Some(Ok(Fun {
            name: self.src[..open_paren].trim(),
            args: {
                let result: Result<Vec<_>, _> = inside
                    .split(',')
                    .map(|tok| parse_quote_string(tok.trim()).map(unescape_quote_string))
                    .collect();
                match result {
                    Ok(args) => args,
                    Err(e) => {
                        return Some(Err(e));
                    }
                }
            },
        }));
        self.src = &self.src[close_paren + 1..];
        ret
    }
}

struct Fun<'s> {
    name: &'s str,
    args: Vec<String>,
}

#[test]
fn test_playlist_parse() {
    let src = r#"
    # This is a test playlist
    title "Test playlist"
    root "/home/me/My Cool Music Folder"
    en play("Cool.mp3")
    en title("Starman Slaughter") mix2("starman-slaughter/Voices.mp3", "starman-slaughter/Inst.mp3")
    "#;
    let decl = PlaylistDecl::parse(src).unwrap();
    assert_eq!(
        decl,
        PlaylistDecl {
            title: Some("Test playlist".into()),
            root: Some("/home/me/My Cool Music Folder".into()),
            entries: vec![
                PlaylistEntry {
                    title: None,
                    play: PlayCmd::Play("Cool.mp3".into())
                },
                PlaylistEntry {
                    title: Some("Starman Slaughter".into()),
                    play: PlayCmd::Mix2(
                        "starman-slaughter/Voices.mp3".into(),
                        "starman-slaughter/Inst.mp3".into()
                    )
                },
            ]
        }
    )
}
