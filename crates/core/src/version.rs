//! 用語のバージョン。
//!
//! - バージョンは小数 1 桁の数（`0.3`・`2.0`）。承認 1 つごとに 0.1 上がり、下がらない。
//! - 中では 10 倍の整数（`0.3` は 3）で持つ。小数で足すと `0.30000000000000004` のような字になりうるため。
//! - 字にする所はここ 1 か所で、いつも小数 1 桁で出す（`2` でなく `2.0`）。
//! - 読む時は、小数 1 桁（`0.3`）か整数（`2`。`2.0` と同じ）を受ける。整数の形は、ほかの道具から取り込む時のため。

use std::fmt;

/// 用語のバージョン（10 倍の整数で持つ）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(u32);

impl Version {
    /// 初めて承認された用語のバージョン（`0.1`）。
    pub const FIRST: Self = Self(1);

    /// 10 倍の整数から作る（保存した値を読む時）。0（`0.0`）はバージョンにしない。
    pub fn from_tenths(tenths: u32) -> Option<Self> {
        (tenths > 0).then_some(Self(tenths))
    }

    /// 10 倍の整数（保存する値）。
    pub fn tenths(self) -> u32 {
        self.0
    }

    /// `0.3`・`2.0`・`2` を読む。符号・空白・頭の余分な 0（`01.2`）・小数 2 桁以上・`0.0`・整数の部が 9 桁以上は受けない。
    pub fn parse(s: &str) -> Option<Self> {
        let (whole, tenth) = match s.split_once('.') {
            Some((whole, frac)) => {
                let &[digit] = frac.as_bytes() else {
                    return None;
                };
                if !digit.is_ascii_digit() {
                    return None;
                }
                (whole, u32::from(digit - b'0'))
            }
            None => (s, 0),
        };
        let bytes = whole.as_bytes();
        // 整数の部は 8 桁まで（API の定義のバージョンの形と同じ）。
        if bytes.is_empty()
            || bytes.len() > 8
            || !bytes.iter().all(u8::is_ascii_digit)
            || (bytes.len() > 1 && bytes[0] == b'0')
        {
            return None;
        }
        let whole: u32 = whole.parse().ok()?;
        Self::from_tenths(whole.checked_mul(10)?.checked_add(tenth)?)
    }

    /// 次のバージョン（0.1 上）。持てる上限を越える時は `None`。
    pub fn next(self) -> Option<Self> {
        self.0.checked_add(1).map(Self)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.0 / 10, self.0 % 10)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 字はいつも小数_1_桁() {
        for (tenths, text) in [
            (1, "0.1"),
            (3, "0.3"),
            (10, "1.0"),
            (20, "2.0"),
            (28, "2.8"),
            (123, "12.3"),
        ] {
            assert_eq!(Version::from_tenths(tenths).unwrap().to_string(), text);
        }
        assert_eq!(Version::FIRST.to_string(), "0.1");
    }

    #[test]
    fn 読んだ字は同じバージョンに戻る() {
        for text in [
            "0.1",
            "0.3",
            "0.9",
            "1.0",
            "1.2",
            "2.8",
            "10.0",
            "99999999.9",
        ] {
            assert_eq!(Version::parse(text).unwrap().to_string(), text, "{text}");
        }
        assert_eq!(Version::parse("2"), Version::parse("2.0"));
        assert_eq!(Version::parse("2").unwrap().tenths(), 20);
    }

    #[test]
    fn 受けない字() {
        for ng in [
            "",
            ".",
            "0",
            "0.0",
            "00.1",
            "01.2",
            "1.",
            ".3",
            "1.23",
            "1.2.3",
            "-1.0",
            "+1.0",
            " 1.0",
            "1.0 ",
            "1,0",
            "1.a",
            "a.1",
            "１.０",
            "100000000.0",
            "429496729.5",
            "4294967296",
        ] {
            assert!(Version::parse(ng).is_none(), "{ng:?}");
        }
        assert!(Version::from_tenths(0).is_none());
    }

    #[test]
    fn 次のバージョンは_0_1_上で_繰り上がる() {
        let v = Version::parse("0.9").unwrap();
        assert_eq!(v.next().unwrap().to_string(), "1.0");
        assert!(Version::parse("1.0").unwrap() > v);
        assert!(Version::from_tenths(u32::MAX).unwrap().next().is_none());
    }
}
