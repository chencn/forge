//! 按词法标点区分 JSX 子文本、标签和表达式。

use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Jsx {
    frames: Vec<Frame>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Frame {
    Tag(usize),
    Children,
    Closing,
    Expression(usize),
}

impl Jsx {
    pub(super) fn is_initial(&self) -> bool {
        self.frames.is_empty()
    }

    pub(super) fn in_text(&self) -> bool {
        matches!(self.frames.last(), Some(Frame::Children))
    }

    pub(super) fn in_tag(&self) -> bool {
        matches!(self.frames.last(), Some(Frame::Tag(0) | Frame::Closing))
    }

    pub(super) fn punctuation(&mut self, source: &[u8], span: Range<usize>) {
        for at in span {
            match (self.frames.last_mut(), source[at]) {
                (Some(frame @ Frame::Children), b'<') if source.get(at + 1) == Some(&b'/') => {
                    *frame = Frame::Closing;
                }
                (Some(Frame::Tag(types)), b'<') => *types += 1,
                (None | Some(Frame::Children | Frame::Expression(_)), b'<')
                    if source.get(at + 1).is_some_and(|byte| {
                        byte.is_ascii_alphabetic()
                            || !byte.is_ascii()
                            || matches!(byte, b'>' | b'_' | b'$')
                    }) =>
                {
                    self.frames.push(Frame::Tag(0));
                }
                (Some(Frame::Tag(types @ 1..)), b'>') => *types -= 1,
                (Some(Frame::Closing), b'>') => {
                    self.frames.pop();
                }
                (Some(frame @ Frame::Tag(0)), b'>') => {
                    if at > 0 && source[at - 1] == b'/' {
                        self.frames.pop();
                    } else {
                        *frame = Frame::Children;
                    }
                }
                (Some(Frame::Tag(_) | Frame::Children), b'{') => {
                    self.frames.push(Frame::Expression(1));
                }
                (Some(Frame::Expression(depth)), b'{') => *depth += 1,
                (Some(Frame::Expression(1)), b'}') => {
                    self.frames.pop();
                }
                (Some(Frame::Expression(depth)), b'}') => *depth -= 1,
                _ => {}
            }
        }
    }

    /// TSX 泛型可用运算符范围标记尖括号。标签的结束括号属于标点范围。
    pub(super) fn operator(&mut self, bytes: &[u8]) {
        if let Some(Frame::Tag(types)) = self.frames.last_mut()
            && bytes.iter().all(|b| matches!(b, b'<' | b'>'))
        {
            for &byte in bytes {
                if byte == b'<' {
                    *types += 1;
                } else if *types > 0 {
                    *types -= 1;
                } else {
                    self.frames.pop();
                    break;
                }
            }
        }
    }
}
