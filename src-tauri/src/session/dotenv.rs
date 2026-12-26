use super::{check_variable_name, Result};
use crate::config::valid_variable_name;
use std::collections::HashSet;

// 관리 창이 이미 가진 입력에서 값을 잘라 쓸 수 있도록 줄별 UTF-16 위치만 돌려준다.
#[derive(serde::Serialize, Debug)]
pub struct Entry {
    line: usize,
    key: String,
    start: usize,
    end: usize,
}

fn literal(raw: &str) -> std::result::Result<(usize, &str), &'static str> {
    let trimmed = raw.trim_start_matches([' ', '\t']);
    let leading = raw.len() - trimmed.len();
    if let Some(quote @ ('\'' | '"')) = trimmed.chars().next() {
        let (value, tail) = trimmed[1..]
            .split_once(quote)
            .ok_or("닫는 따옴표가 필요합니다.")?;
        if !(tail.is_empty()
            || (tail.starts_with([' ', '\t'])
                && (tail.trim().is_empty() || tail.trim_start().starts_with('#'))))
        {
            return Err("닫는 따옴표 뒤에는 공백과 주석만 올 수 있습니다.");
        }
        return Ok((leading + 1, value));
    }
    // 따옴표 밖에서는 공백이나 탭 다음의 #만 주석이다.
    let end = raw
        .match_indices('#')
        .find(|(i, _)| raw[..*i].ends_with([' ', '\t']))
        .map_or(raw.len(), |(i, _)| i);
    Ok((leading, raw[..end].trim_matches([' ', '\t'])))
}

pub fn parse(text: &str, existing: &[String]) -> Result<Vec<Entry>> {
    let existing: HashSet<_> = existing.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let error = |reason: &str| format!("{}행 · {reason}", i + 1);
        if line.contains(['\0', '\r']) {
            return Err(error("NUL 또는 지원하지 않는 줄바꿈이 있습니다."));
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (key, raw) = trimmed
            .split_once('=')
            .ok_or_else(|| error("이름과 값을 = 로 구분하세요."))?;
        let key = key.trim_end_matches([' ', '\t']);
        if !valid_variable_name(key) {
            return Err(error(
                "변수 이름은 영문 또는 _로 시작하고 영숫자와 _만 허용합니다.",
            ));
        }
        check_variable_name(key)
            .map_err(|_| error("실행 환경을 변경하는 키는 지원하지 않습니다."))?;
        if existing.contains(key) {
            return Err(error("편집 중인 변수와 이름이 겹칩니다."));
        }
        if !seen.insert(key) {
            return Err(error("붙여넣은 내용에 같은 이름이 두 번 있습니다."));
        }
        let (offset, value) = literal(raw).map_err(error)?;
        // 값 앞에는 ASCII 이름, 공백, 탭, 등호, 여는 따옴표만 있다.
        let start = line.len() - raw.len() + offset;
        entries.push(Entry {
            line: i + 1,
            key: key.into(),
            start,
            end: start + value.encode_utf16().count(),
        });
    }
    if entries.is_empty() {
        return Err("추가할 변수가 없습니다.".into());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_contains_only_keys_and_utf16_ranges() {
        let text = "  # 주석\r\n\n A =  가😀=x#y  # comment\r\nB='  #  '\nC=\nD=\"$(echo test) $A\"\nE= # comment\nF=#abc\nG=\t  \n";
        let entries = parse(text, &[]).unwrap();
        assert_eq!(entries.len(), 7);
        for (item, expected) in
            entries
                .iter()
                .zip(["가😀=x#y", "  #  ", "", "$(echo test) $A", "", "#abc", ""])
        {
            let line = text
                .lines()
                .nth(item.line - 1)
                .unwrap()
                .encode_utf16()
                .collect::<Vec<_>>();
            assert_eq!(
                String::from_utf16(&line[item.start..item.end]).unwrap(),
                expected
            );
        }
        let json = serde_json::to_string(&entries).unwrap();
        assert!(!json.contains("echo") && !json.contains("😀") && !json.contains("value"));
    }

    #[test]
    fn errors_locate_the_line_without_echoing_input() {
        for bad in [
            "A=private",
            "EXISTING=private",
            "9invalid=private",
            "PATH=private",
            "dyld_test=private",
            "private",
            "B=private\0",
            "B='private",
            "B=\"private\"oops",
            "B=private\rC=y",
        ] {
            let err = parse(&format!("A=ok\r\n#x\n{bad}"), &["EXISTING".into()]).unwrap_err();
            assert!(err.starts_with("3행") && !err.contains("private"));
        }
        assert!(parse(" \n# x\r\n", &[]).is_err());
    }
}
