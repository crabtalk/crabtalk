//! A tape: one invocation's answers from outside the guest, in the order it got
//! them, kept so the invocation can be run again against them.
//!
//! Every hosted syscall is recorded with a sha256 of its request as the guest
//! made it, before a host substitutes anything into it, and the answer it got;
//! the clock and the random source with what they returned. A replay answers
//! each from the tape and refuses a request whose digest differs. The signature
//! of a signed URL is zeros in both, so no tape holds a URL that works.

use crate::Refused;
use anyhow::{Context, Result, bail};
use memchr::memmem;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::HashSet, sync::Arc};

/// The most bytes of answers one tape holds. Past it the tape stops recording
/// and is marked incomplete.
pub const MAX_TAPE: usize = 4 << 20;

/// What a URL signed for AWS holds its signature under.
const SIGNATURE: &[u8] = b"X-Amz-Signature=";

/// One invocation's answers, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tape {
    pub entries: Vec<Entry>,
    /// Every answer is recorded; `false` once [`MAX_TAPE`] cut it.
    pub complete: bool,
}

/// One answer from outside the guest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The syscall's name.
    pub syscall: String,
    /// sha256 of the request; zero for the clock and the random source.
    pub asked: [u8; 32],
    pub answer: Answer,
}

/// What a syscall answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The bytes staged for the guest, or the random source's.
    Done(Vec<u8>),
    /// It ran and failed.
    Failed(String),
    /// It refused, and nothing ran.
    Refused(String),
    /// The clock's reading.
    Number(u64),
}

impl Answer {
    /// What a syscall's reply is recorded as.
    pub(crate) fn of(reply: &Result<Vec<u8>>) -> Self {
        match reply {
            Ok(bytes) => Answer::Done(unsigned(bytes).into_owned()),
            Err(error)
                if error
                    .chain()
                    .any(|cause| cause.downcast_ref::<Refused>().is_some()) =>
            {
                Answer::Refused(error.to_string())
            }
            Err(error) => Answer::Failed(error.to_string()),
        }
    }

    /// The reply a recorded answer stands for.
    pub(crate) fn reply(self) -> Result<Vec<u8>> {
        match self {
            Answer::Done(bytes) => Ok(bytes),
            Answer::Failed(message) => Err(anyhow::anyhow!(message)),
            Answer::Refused(message) => Err(Refused(message).into()),
            Answer::Number(number) => Ok(number.to_le_bytes().to_vec()),
        }
    }
}

/// What an invocation does with a tape.
pub enum Taping {
    Off,
    /// Record one into the recorder, however the invocation ends.
    Record(Recorder),
    /// Answer from `tape`. The doors of the syscalls in `through` run too,
    /// their answers discarded: a replay's logs are emitted where it runs.
    Replay {
        tape: Tape,
        through: Vec<String>,
    },
}

/// A tape being recorded or played, shared by an invocation's syscalls.
pub(crate) type Deck = Arc<Mutex<Playing>>;

pub(crate) enum Playing {
    Recording {
        tape: Tape,
        bytes: usize,
    },
    Replaying {
        tape: Tape,
        at: usize,
        through: HashSet<String>,
    },
}

/// A tape being recorded, read by whoever started the invocation once it
/// has ended, trapped or not.
#[derive(Clone)]
pub struct Recorder(Deck);

impl Default for Recorder {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Playing::Recording {
            tape: Tape {
                entries: Vec::new(),
                complete: true,
            },
            bytes: 0,
        })))
    }
}

impl Recorder {
    /// What was recorded, taken out.
    pub fn tape(&self) -> Tape {
        self.0.lock().recorded().unwrap_or_default()
    }
}

impl Taping {
    pub(crate) fn deck(self) -> Option<Deck> {
        let playing = match self {
            Taping::Off => return None,
            Taping::Record(recorder) => return Some(recorder.0),
            Taping::Replay { tape, through } => Playing::Replaying {
                tape,
                at: 0,
                through: through.into_iter().collect(),
            },
        };
        Some(Arc::new(Mutex::new(playing)))
    }
}

impl Playing {
    /// Add `answer` to `syscall`, asked as `asked`, on a tape being recorded.
    pub(crate) fn record(&mut self, syscall: &str, asked: [u8; 32], answer: Answer) {
        let Playing::Recording { tape, bytes } = self else {
            return;
        };
        if !tape.complete {
            return;
        }
        *bytes += match &answer {
            Answer::Done(bytes) => bytes.len(),
            Answer::Failed(text) | Answer::Refused(text) => text.len(),
            Answer::Number(_) => 8,
        } + 37
            + syscall.len();
        if *bytes > MAX_TAPE {
            tape.complete = false;
            return;
        }
        tape.entries.push(Entry {
            syscall: syscall.to_owned(),
            asked,
            answer,
        });
    }

    /// The recorded answer to the next syscall, refused when it is not
    /// `syscall` asked as `digest`. `None` while recording.
    pub(crate) fn replay(&mut self, syscall: &str, digest: [u8; 32]) -> Option<Result<Answer>> {
        let Playing::Replaying { tape, at, .. } = self else {
            return None;
        };
        let position = *at + 1;
        let Some(entry) = tape.entries.get_mut(*at) else {
            return Some(Err(match tape.complete {
                true => anyhow::anyhow!(
                    "diverged at syscall {position}: asked {syscall}, and the call made no more"
                ),
                false => anyhow::anyhow!(
                    "the tape was cut at syscall {position}, where the recording stopped"
                ),
            }));
        };
        if entry.syscall != syscall || entry.asked != digest {
            return Some(Err(anyhow::anyhow!(
                "diverged at syscall {position}: asked {syscall} {}, recorded {} {}; the code took another path",
                hex::encode(&digest[..6]),
                entry.syscall,
                hex::encode(&entry.asked[..6]),
            )));
        }
        *at += 1;
        Some(Ok(std::mem::replace(&mut entry.answer, Answer::Number(0))))
    }

    /// Whether a replay runs `syscall`'s door too.
    pub(crate) fn through(&self, syscall: &str) -> bool {
        matches!(self, Playing::Replaying { through, .. } if through.contains(syscall))
    }

    /// The tape recorded, taken out.
    pub(crate) fn recorded(&mut self) -> Option<Tape> {
        match self {
            Playing::Recording { tape, .. } => Some(std::mem::take(tape)),
            Playing::Replaying { .. } => None,
        }
    }
}

/// sha256 of `request`, or zero for none.
pub(crate) fn asked(request: &[u8]) -> [u8; 32] {
    match request.is_empty() {
        true => [0; 32],
        false => Sha256::digest(unsigned(request)).into(),
    }
}

/// `bytes` at the same length, the signature of every signed URL in it zeros.
fn unsigned(bytes: &[u8]) -> Cow<'_, [u8]> {
    let mut bytes = Cow::Borrowed(bytes);
    let mut from = 0;
    while let Some(found) = memmem::find(&bytes[from..], SIGNATURE) {
        from += found + SIGNATURE.len();
        let signature = bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_hexdigit())
            .count();
        bytes.to_mut()[from..from + signature].fill(b'0');
        from += signature;
    }
    bytes
}

/// The tape as bytes: `1` or `0` for complete, then each entry as its
/// syscall's `u32`-prefixed name, its digest, a kind byte, and a little-endian number or a
/// `u32`-prefixed body.
impl From<&Tape> for Vec<u8> {
    fn from(tape: &Tape) -> Self {
        let mut bytes = vec![u8::from(tape.complete)];
        for entry in &tape.entries {
            bytes.extend((entry.syscall.len() as u32).to_le_bytes());
            bytes.extend(entry.syscall.as_bytes());
            bytes.extend(entry.asked);
            let (kind, body): (u8, &[u8]) = match &entry.answer {
                Answer::Done(body) => (0, body),
                Answer::Failed(text) => (1, text.as_bytes()),
                Answer::Refused(text) => (2, text.as_bytes()),
                Answer::Number(number) => {
                    bytes.push(3);
                    bytes.extend(number.to_le_bytes());
                    continue;
                }
            };
            bytes.push(kind);
            bytes.extend((body.len() as u32).to_le_bytes());
            bytes.extend(body);
        }
        bytes
    }
}

impl TryFrom<&[u8]> for Tape {
    type Error = anyhow::Error;

    fn try_from(bytes: &[u8]) -> Result<Self> {
        let mut rest = bytes;
        let mut take = |n: usize| -> Result<&[u8]> {
            let (head, tail) = rest.split_at_checked(n).context("the tape is cut short")?;
            rest = tail;
            Ok(head)
        };
        let complete = match take(1)?[0] {
            0 => false,
            1 => true,
            other => bail!("a tape does not open with {other}"),
        };
        let mut entries = Vec::new();
        let mut left = bytes.len() - 1;
        while left > 0 {
            let named = u32::from_le_bytes(take(4)?.try_into()?) as usize;
            let syscall = String::from_utf8(take(named)?.to_vec())?;
            let asked: [u8; 32] = take(32)?.try_into()?;
            let kind = take(1)?[0];
            let (answer, read) = match kind {
                3 => (Answer::Number(u64::from_le_bytes(take(8)?.try_into()?)), 8),
                0..=2 => {
                    let length = u32::from_le_bytes(take(4)?.try_into()?) as usize;
                    let body = take(length)?.to_vec();
                    let answer = match kind {
                        0 => Answer::Done(body),
                        1 => Answer::Failed(String::from_utf8(body)?),
                        _ => Answer::Refused(String::from_utf8(body)?),
                    };
                    (answer, 4 + length)
                }
                other => bail!("a tape's answer is not of kind {other}"),
            };
            left -= 37 + named + read;
            entries.push(Entry {
                syscall,
                asked,
                answer,
            });
        }
        Ok(Tape { entries, complete })
    }
}
