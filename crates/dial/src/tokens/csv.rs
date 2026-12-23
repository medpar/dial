//! CSV as spreadsheets write and read it: quoted fields may span lines, and
//! stray quotes are taken literally.

/// Splits a document into rows. Rows may differ in length; empty lines are
/// skipped.
pub fn read(text: &str) -> Vec<Vec<String>> {
    let mut lines = text
        .split_inclusive('\n')
        .map(|line| match line.strip_suffix("\r\n") {
            Some(body) => (body, "\n"),
            None => match line.strip_suffix('\n') {
                Some(body) => (body, "\n"),
                None => (line.strip_suffix('\r').unwrap_or(line), ""),
            },
        });
    let mut rows = Vec::new();
    while let Some((mut line, mut end)) = lines.next() {
        if line.is_empty() {
            continue;
        }
        let mut row = Vec::new();
        'fields: loop {
            let Some(quoted) = line.strip_prefix('"') else {
                match line.split_once(',') {
                    Some((field, rest)) => {
                        row.push(field.to_string());
                        line = rest;
                        continue;
                    }
                    None => {
                        row.push(line.to_string());
                        break;
                    }
                }
            };
            line = quoted;
            let mut field = String::new();
            loop {
                let Some((text, rest)) = line.split_once('"') else {
                    // The field goes on in the next line, if there is one.
                    field.push_str(line);
                    field.push_str(end);
                    match lines.next() {
                        Some(next) => (line, end) = next,
                        None => {
                            row.push(field);
                            break 'fields;
                        }
                    }
                    continue;
                };
                field.push_str(text);
                line = rest;
                if let Some(rest) = line.strip_prefix('"') {
                    field.push('"');
                    line = rest;
                } else if let Some(rest) = line.strip_prefix(',') {
                    line = rest;
                    row.push(field);
                    continue 'fields;
                } else if line.is_empty() {
                    row.push(field);
                    break 'fields;
                } else {
                    field.push('"');
                }
            }
        }
        rows.push(row);
    }
    rows
}

/// Appends one row to `out`.
pub fn write_row<S: AsRef<str>>(out: &mut String, fields: &[S]) {
    for (i, field) in fields.iter().map(AsRef::as_ref).enumerate() {
        if i > 0 {
            out.push(',');
        }
        let quote = field.contains([',', '"', '\r', '\n'])
            || field.starts_with(char::is_whitespace)
            || field == r"\.";
        if quote {
            out.push('"');
            out.push_str(&field.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(field);
        }
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading() {
        for (text, want) in [
            ("a,b\r\n\r\n1,\n", vec![vec!["a", "b"], vec!["1", ""]]),
            ("\"x, \"\"y\"\"\",z", vec![vec!["x, \"y\"", "z"]]),
            (
                "\"two\r\nlines\",b\nc",
                vec![vec!["two\nlines", "b"], vec!["c"]],
            ),
            (
                "a \"quoted\" word,\"b\"ad\"\n",
                vec![vec!["a \"quoted\" word", "b\"ad"]],
            ),
            ("\"open\nend\n", vec![vec!["open\nend\n"]]),
            ("a\r", vec![vec!["a"]]),
            ("", vec![]),
        ] {
            assert_eq!(read(text), want, "{text:?}");
        }
    }

    #[test]
    fn writing() {
        let mut out = String::new();
        write_row(
            &mut out,
            &["a", "", "b,c", "say \"hi\"", " lead", "two\nlines", r"\."],
        );
        assert_eq!(
            out,
            "a,,\"b,c\",\"say \"\"hi\"\"\",\" lead\",\"two\nlines\",\"\\.\"\n"
        );
    }
}
