pub fn format_traceback_lines<'a>(
    frames: impl Iterator<Item = (&'a str, usize, &'a str)>,
) -> Vec<String> {
    frames
        .map(|(file, line, function_name)| {
            format!("File \"{file}\", line {line}, in {function_name}")
        })
        .collect()
}
