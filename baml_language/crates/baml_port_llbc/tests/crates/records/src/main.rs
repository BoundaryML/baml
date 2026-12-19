//! Functions that log: the record each makes borrows its text for the call
//! to the logger alone, and the logger is in a crate that stays in Rust.

struct Job {
    name: String,
    steps: Vec<u32>,
}

fn total(job: &Job) -> u32 {
    let mut sum = 0;
    for step in &job.steps {
        log::debug!("step {step} of {}", job.name);
        sum += step;
    }
    log::info!("{} took {sum}", job.name);
    sum
}

fn checked(job: &Job, limit: u32) -> Result<u32, String> {
    let sum = total(job);
    if sum > limit {
        log::warn!(target: "limits", "{} is over {limit}", job.name);
        return Err(format!("{} is over", job.name));
    }
    if log::log_enabled!(log::Level::Info) {
        log::info!("within {limit}");
    }
    Ok(sum)
}

fn main() {
    sink::install();
    let job = Job {
        name: "build".to_owned(),
        steps: vec![3, 4, 5],
    };
    println!("{}", total(&job));
    println!("{:?}", checked(&job, 10));
    println!("{:?}", checked(&job, 20));
    log::error!("done");
}
