use serde::Serialize;
use serde_json::Value;
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

fn csv_field(value: &Value) -> String {
    let text = match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if text.contains([',', '"', '\n']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text
    }
}

/// Writes `<stem>.jsonl` (one JSON object per line) and `<stem>.csv` with a header row.
pub fn write_records<T: Serialize>(
    directory: &Path,
    stem: &str,
    records: &[T],
) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(directory)?;
    let mut jsonl = BufWriter::new(File::create(directory.join(format!("{stem}.jsonl")))?);
    let mut csv = BufWriter::new(File::create(directory.join(format!("{stem}.csv")))?);
    let mut header: Option<Vec<String>> = None;
    for record in records {
        let value = serde_json::to_value(record)?;
        writeln!(jsonl, "{value}")?;
        let object = value.as_object().ok_or("record is not an object")?;
        let columns = header.get_or_insert_with(|| object.keys().cloned().collect());
        if csv.stream_position_is_start() {
            writeln!(csv, "{}", columns.join(","))?;
        }
        let row: Vec<String> = columns
            .iter()
            .map(|column| csv_field(object.get(column).unwrap_or(&Value::Null)))
            .collect();
        writeln!(csv, "{}", row.join(","))?;
    }
    jsonl.flush()?;
    csv.flush()?;
    Ok(())
}

trait StartOfStream {
    fn stream_position_is_start(&mut self) -> bool;
}

impl StartOfStream for BufWriter<File> {
    fn stream_position_is_start(&mut self) -> bool {
        use std::io::Seek;
        self.stream_position().is_ok_and(|position| position == 0)
    }
}
