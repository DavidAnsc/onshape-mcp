//! Measures how much memory the browser uses, RAM and swap together, and stops it at a limit.
//!
//! The Pi's kernel can't limit a group of processes and neither can macOS, so the server does it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

const INTERVAL: Duration = Duration::from_millis(500);

/// A process and everything it started, itself first.
pub fn family(root: i32) -> Vec<i32> {
  let mut family = vec![root];
  let mut next = 0;
  let children = system::children();
  while next < family.len() {
    let more = children(family[next]);
    family.extend(more);
    next += 1;
  }
  family
}

/// The memory of a process and everything it started, in MB.
pub fn used_mb(root: i32) -> u64 {
  family(root).into_iter().map(system::bytes).sum::<u64>() / 1_000_000
}

/// How much memory the computer has left without using swap, in MB, if that is known.
pub fn free_mb() -> Option<u64> {
  system::free().map(|bytes| bytes / 1_000_000)
}

/// Stop a process and everything it started, without letting them finish.
pub fn kill(root: i32) {
  for process in family(root).into_iter().rev() {
    // SAFETY: only sends a signal.
    unsafe { libc::kill(process, libc::SIGKILL) };
  }
}

pub fn is_running(process: i32) -> bool {
  // SAFETY: signal 0 only checks if the process is there.
  process > 0 && unsafe { libc::kill(process, 0) } == 0
}

/// Watches a process from a thread of its own, so that nothing the server does delays it.
pub struct Watch {
  pub root: i32,
  now: AtomicU64,
  peak: AtomicU64,
  exceeded: AtomicBool,
  done: AtomicBool,
}

impl Watch {
  pub fn start(root: i32, max_mb: u64) -> Arc<Self> {
    let watch = Arc::new(Self {
      root,
      now: AtomicU64::new(0),
      peak: AtomicU64::new(0),
      exceeded: AtomicBool::new(false),
      done: AtomicBool::new(false),
    });
    let watching = watch.clone();
    std::thread::spawn(move || {
      while !watching.done.load(Relaxed) {
        let used = used_mb(root);
        watching.now.store(used, Relaxed);
        watching.peak.fetch_max(used, Relaxed);
        if used > max_mb {
          watching.exceeded.store(true, Relaxed);
          kill(root);
          return;
        }
        std::thread::sleep(INTERVAL);
      }
    });
    watch
  }

  pub fn now(&self) -> u64 {
    self.now.load(Relaxed)
  }

  pub fn peak(&self) -> u64 {
    self.peak.load(Relaxed)
  }

  /// Whether the process was stopped because it used too much.
  pub fn exceeded(&self) -> bool {
    self.exceeded.load(Relaxed)
  }

  pub fn end(&self) {
    self.done.store(true, Relaxed);
  }
}

#[cfg(not(target_os = "macos"))]
mod system {
  use std::collections::HashMap;

  /// A function that lists what a process started.
  pub fn children() -> impl Fn(i32) -> Vec<i32> {
    let mut children: HashMap<i32, Vec<i32>> = HashMap::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
      let Some(process) = entry
        .file_name()
        .to_str()
        .and_then(|name| name.parse().ok())
      else {
        continue;
      };
      let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
      // The name comes first, in brackets, and may have spaces. The parent is two fields later.
      let parent = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(1)?.parse().ok());
      if let Some(parent) = parent {
        children.entry(parent).or_default().push(process);
      }
    }
    move |process| children.get(&process).cloned().unwrap_or_default()
  }

  /// Add up some lines such as "Pss:   1234 kB".
  fn sum(path: &str, names: &[&str]) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    let lines = text.lines().filter_map(|line| line.split_once(':'));
    let numbers = lines
      .filter(|(name, _)| names.contains(name))
      .filter_map(|(_, value)| value.split_whitespace().next()?.parse::<u64>().ok());
    Some(numbers.sum::<u64>() * 1024)
  }

  /// Shared memory is divided between the processes that share it.
  pub fn bytes(process: i32) -> u64 {
    let path = format!("/proc/{process}/smaps_rollup");
    sum(&path, &["Pss", "SwapPss"]).unwrap_or(0)
  }

  pub fn free() -> Option<u64> {
    sum("/proc/meminfo", &["MemAvailable"])
  }
}

#[cfg(target_os = "macos")]
mod system {
  use std::ffi::CStr;
  use std::mem::{size_of, zeroed};
  use std::ptr::null_mut;

  const MOST_CHILDREN: usize = 1024;

  /// A function that lists what a process started.
  pub fn children() -> impl Fn(i32) -> Vec<i32> {
    |process| {
      let mut found = vec![0i32; MOST_CHILDREN];
      let size = (MOST_CHILDREN * size_of::<i32>()) as i32;
      // SAFETY: the buffer has the size that is given.
      unsafe { libc::proc_listchildpids(process, found.as_mut_ptr().cast(), size) };
      found.retain(|child| *child > 0);
      found
    }
  }

  /// What Activity Monitor calls "Memory", which includes compressed and swapped memory.
  pub fn bytes(process: i32) -> u64 {
    // SAFETY: the buffer is the type that belongs to this version of the call.
    unsafe {
      let mut usage: libc::rusage_info_v4 = zeroed();
      let buffer = (&raw mut usage).cast();
      match libc::proc_pid_rusage(process, libc::RUSAGE_INFO_V4, buffer) {
        0 => usage.ri_phys_footprint,
        _ => 0,
      }
    }
  }

  fn setting<T>(name: &CStr) -> Option<T> {
    // SAFETY: the callers ask for the type that each setting has, and the size is checked.
    unsafe {
      let mut value: T = zeroed();
      let mut size = size_of::<T>();
      let result = libc::sysctlbyname(
        name.as_ptr(),
        (&raw mut value).cast(),
        &mut size,
        null_mut(),
        0,
      );
      (result == 0 && size == size_of::<T>()).then_some(value)
    }
  }

  pub fn free() -> Option<u64> {
    let percent: i32 = setting(c"kern.memorystatus_level")?;
    let total: u64 = setting(c"hw.memsize")?;
    Some(total / 100 * u64::try_from(percent).ok()?)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn counts_what_a_process_started_and_stops_it() {
    let mut shell = std::process::Command::new("sh")
      .args(["-c", "sleep 30 & sleep 30; true"])
      .spawn()
      .unwrap();
    let root = shell.id() as i32;
    std::thread::sleep(Duration::from_millis(300));
    let everything = family(root);
    assert_eq!(everything.len(), 3, "{everything:?}");
    assert!(everything.iter().all(|process| system::bytes(*process) > 0));
    kill(root);
    shell.wait().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert!(!is_running(root));
  }

  #[test]
  fn stops_what_uses_too_much() {
    // Hold incompressible bytes in tail until the input closes.
    let script = "(head -c 30000000 /dev/urandom; sleep 30) | tail -c 30000000";
    let start = |max_mb| {
      let shell = std::process::Command::new("sh")
        .args(["-c", script])
        .stdout(std::process::Stdio::null())
        .spawn();
      let shell = shell.unwrap();
      let watch = Watch::start(shell.id() as i32, max_mb);
      std::thread::sleep(Duration::from_millis(1500));
      (shell, watch)
    };
    let (mut small, watch) = start(1000);
    watch.end();
    kill(watch.root);
    small.wait().unwrap();
    assert!(!watch.exceeded());
    assert!((25..500).contains(&watch.peak()), "{} MB", watch.peak());

    let (mut large, watch) = start(15);
    assert!(watch.exceeded());
    assert!(!large.wait().unwrap().success());
  }

  #[test]
  fn knows_how_much_is_free() {
    let free = free_mb();
    #[cfg(target_os = "linux")]
    assert!(free.is_some());
    assert!(free.is_none_or(|mb| mb > 0));
  }
}
