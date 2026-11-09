//! The memory this process may use, and how many processes the kernel killed
//! because memory ran out (OOM kills).
//!
//! On Linux both come from this process's own cgroup: the path
//! `/proc/self/cgroup` gives it, under the mount `/proc/self/mountinfo` gives
//! for its hierarchy, so a cgroup namespace (or none, as in a container
//! started with `--cgroupns host`) or a hierarchy mounted elsewhere than
//! `/sys/fs/cgroup` is read where it is. The memory controller of cgroup v1
//! counts when cgroup v2 has none. Elsewhere only physical memory is known,
//! and no kills are counted.

use std::path::{Path, PathBuf};

/// The memory this process may use: the lowest of the cgroup v2 limits
/// (`memory.max`) on its cgroup and its parents, the cgroup v1 limits
/// (`memory.limit_in_bytes`) likewise, and physical memory. In a container,
/// physical memory is the whole machine's.
pub fn limit() -> Option<u64> {
    let cgroups = system().map(Cgroups::of);
    let limit = cgroups.and_then(|c| c.limit());
    physical_memory().into_iter().chain(limit).min()
}

/// The count of OOM kills in this process's cgroup, taken when a run's
/// checks start, to compare with when they end.
pub struct OomKills {
    counter: PathBuf,
    before: u64,
}

impl OomKills {
    /// Take the count now. `None` when there is none to read: not on Linux,
    /// or no counter found.
    pub fn start() -> Option<Self> {
        let counter = Cgroups::of(system()?).oom_counter()?;
        let before = oom_kill(&counter)?;
        Some(Self { counter, before })
    }

    /// How many processes the kernel killed since [`OomKills::start`], when
    /// it killed any.
    pub fn since(&self) -> Option<u64> {
        let now = oom_kill(&self.counter)?;
        now.checked_sub(self.before).filter(|&n| n > 0)
    }
}

/// The root of the system's files, where cgroups are read: only on Linux.
fn system() -> Option<&'static Path> {
    cfg!(target_os = "linux").then(|| Path::new("/"))
}

/// The `oom_kill` count in `file`, whose lines are `name value`
/// (`memory.events`, `memory.oom_control`, `/proc/vmstat`).
fn oom_kill(file: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(file).ok()?;
    let value = text.lines().find_map(|l| l.strip_prefix("oom_kill "))?;
    value.trim().parse().ok()
}

/// Where this process's cgroups are, in the files under a root (`/` but in
/// tests).
struct Cgroups {
    /// Its cgroup v2.
    v2: Option<Cgroup>,
    /// Its cgroup v1 of the memory controller.
    v1: Option<Cgroup>,
    /// Its cgroup v2 is the root cgroup, which has no `memory.events`.
    in_root: bool,
    vmstat: PathBuf,
}

/// A cgroup's folder, under the mount point of its hierarchy.
struct Cgroup {
    dir: PathBuf,
    mount: PathBuf,
}

impl Cgroups {
    fn of(root: &Path) -> Self {
        let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap_or_default();
        let own = read("proc/self/cgroup");
        let mounts = read("proc/self/mountinfo");
        // Each line is `id:controllers:path`; cgroup v2's is `0::path`.
        let path = |v2: bool| {
            own.lines().find_map(|l| {
                let mut f = l.splitn(3, ':');
                let (id, controllers, path) = (f.next()?, f.next()?, f.next()?);
                let wanted = if v2 {
                    id == "0" && controllers.is_empty()
                } else {
                    controllers.split(',').any(|c| c == "memory")
                };
                wanted.then_some(path)
            })
        };
        let v2_path = path(true);
        let v2 = v2_path.and_then(|p| find(root, &mounts, p, |kind, _| kind == "cgroup2"));
        let v1 = path(false).and_then(|p| {
            find(root, &mounts, p, |kind, options| {
                kind == "cgroup" && options.split(',').any(|o| o == "memory")
            })
        });
        Self {
            v2,
            v1,
            in_root: v2_path == Some("/"),
            vmstat: root.join("proc/vmstat"),
        }
    }

    /// The lowest memory limit on the cgroup or a parent, in either
    /// hierarchy. "max" (v2) is none.
    fn limit(&self) -> Option<u64> {
        let v2 = self.v2.iter().flat_map(|c| c.up("memory.max"));
        let v1 = self.v1.iter().flat_map(|c| c.up("memory.limit_in_bytes"));
        v2.chain(v1).min()
    }

    /// The file that counts the OOM kills in this cgroup: cgroup v2's
    /// `memory.events`, else cgroup v1's `memory.oom_control`, else, in the
    /// root cgroup (which has no `memory.events`), `/proc/vmstat`, which
    /// counts the whole machine's.
    fn oom_counter(&self) -> Option<PathBuf> {
        let counts = |file: PathBuf| oom_kill(&file).is_some().then_some(file);
        let events = self.v2.as_ref().map(|c| c.dir.join("memory.events"));
        let control = self.v1.as_ref().map(|c| c.dir.join("memory.oom_control"));
        let root = self.in_root && events.as_ref().is_some_and(|e| !e.exists());
        events
            .and_then(counts)
            .or_else(|| control.and_then(counts))
            .or_else(|| root.then(|| counts(self.vmstat.clone())).flatten())
    }
}

impl Cgroup {
    /// The numbers in `file` of this cgroup and of each parent up to the
    /// mount, where one is set.
    fn up<'a>(&'a self, file: &'a str) -> impl Iterator<Item = u64> + 'a {
        self.dir
            .ancestors()
            .take_while(|d| d.starts_with(&self.mount))
            .filter_map(move |d| std::fs::read_to_string(d.join(file)).ok())
            .filter_map(|n| n.trim().parse().ok())
    }
}

/// The folder of the cgroup at `path` (as `/proc/self/cgroup` names it),
/// under the first mount in `mounts` (the text of `/proc/self/mountinfo`)
/// whose file system type and options `is` accepts and that holds it, with
/// the mount points read under `root`.
fn find(root: &Path, mounts: &str, path: &str, is: impl Fn(&str, &str) -> bool) -> Option<Cgroup> {
    mounts.lines().find_map(|line| {
        // `id parent dev root mount-point options [optional...] - type source super-options`
        let (left, right) = line.split_once(" - ")?;
        let left: Vec<&str> = left.split(' ').collect();
        let mut right = right.split(' ');
        let (kind, options) = (right.next()?, right.nth(1).unwrap_or(""));
        let (mount_root, mount_point) = (*left.get(3)?, *left.get(4)?);
        if !is(kind, options) {
            return None;
        }
        // The mount shows the hierarchy from its own root down.
        let under = match mount_root {
            "/" => path,
            r => path
                .strip_prefix(r)
                .filter(|rest| rest.is_empty() || rest.starts_with('/'))?,
        };
        let mount = root.join(mount_point.trim_start_matches('/'));
        let dir = mount.join(under.trim_start_matches('/'));
        dir.is_dir().then_some(Cgroup { dir, mount })
    })
}

#[cfg(unix)]
fn physical_memory() -> Option<u64> {
    // SAFETY: sysconf only reads system values.
    let (pages, size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    (pages > 0 && size > 0).then(|| pages as u64 * size as u64)
}

#[cfg(windows)]
fn physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a MEMORYSTATUSEX with its length set, as the call
    // requires.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake root: `files` written under it, each a path and its text.
    fn root(files: &[(&str, &str)]) -> tempfile::TempDir {
        let root = crate::private_temp_dir("ov-cgroup-").unwrap();
        for (path, text) in files {
            let path = root.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        root
    }

    /// What is seen from `root`: the file that counts OOM kills (relative to
    /// it), its count, and the memory limit.
    fn seen(root: &Path) -> (Option<String>, Option<u64>, Option<u64>) {
        let c = Cgroups::of(root);
        let counter = c.oom_counter();
        let count = counter.as_deref().and_then(oom_kill);
        let at = counter.map(|p| p.strip_prefix(root).unwrap().display().to_string());
        (at, count, c.limit())
    }

    const V2_MOUNT: &str =
        "30 23 0:26 / /sys/fs/cgroup rw,nosuid,nodev,noexec,relatime shared:4 - cgroup2 cgroup2 rw\n";
    const EVENTS: &str = "low 0\nhigh 0\nmax 9\noom 2\noom_kill 2\noom_group_kill 0\n";
    const VMSTAT: &str = "pgfault 100\noom_kill 43\n";

    #[test]
    fn cgroup_v2_nested_counts_its_own_kills_and_the_lowest_limit_above() {
        let leaf = "sys/fs/cgroup/user.slice/app.slice/run.scope";
        let r = root(&[
            ("proc/self/cgroup", "0::/user.slice/app.slice/run.scope\n"),
            ("proc/self/mountinfo", V2_MOUNT),
            ("proc/vmstat", VMSTAT),
            ("sys/fs/cgroup/user.slice/memory.max", "max\n"),
            (
                "sys/fs/cgroup/user.slice/app.slice/memory.max",
                "1073741824\n",
            ),
            (
                "sys/fs/cgroup/user.slice/app.slice/memory.events",
                "oom_kill 7\n",
            ),
            (&format!("{leaf}/memory.max"), "2147483648\n"),
            (&format!("{leaf}/memory.events"), EVENTS),
        ]);
        let at = format!("{leaf}/memory.events");
        assert_eq!(seen(r.path()), (Some(at), Some(2), Some(1 << 30)));
        // No limit anywhere: none; "max" is no limit.
        std::fs::write(
            r.path()
                .join("sys/fs/cgroup/user.slice/app.slice/memory.max"),
            "max",
        )
        .unwrap();
        std::fs::write(r.path().join(leaf).join("memory.max"), "max").unwrap();
        assert_eq!(seen(r.path()).2, None);
    }

    #[test]
    fn a_container_reads_its_own_cgroup_where_the_mount_shows_it() {
        // A cgroup namespace of its own: the cgroup is the mount's root, which
        // holds memory.events. /proc/vmstat counts other containers' kills
        // and is not read.
        let r = root(&[
            ("proc/self/cgroup", "0::/\n"),
            ("proc/self/mountinfo", V2_MOUNT),
            ("proc/vmstat", VMSTAT),
            ("sys/fs/cgroup/memory.max", "4294967296\n"),
            ("sys/fs/cgroup/memory.events", EVENTS),
        ]);
        let at = "sys/fs/cgroup/memory.events".to_string();
        assert_eq!(seen(r.path()), (Some(at), Some(2), Some(4 << 30)));

        // --cgroupns host: the cgroup is named by its whole path, the mount
        // shows the whole tree, and its root has no memory.events. The mount
        // point is wherever mountinfo says.
        let id = "a7849031e839";
        let r = root(&[
            ("proc/self/cgroup", &format!("0::/docker/{id}\n")),
            (
                "proc/self/mountinfo",
                "22 1 0:5 / /proc rw - proc proc rw\n\
                 31 22 0:26 / /run/cg rw,relatime - cgroup2 cgroup2 rw,nsdelegate\n",
            ),
            ("proc/vmstat", VMSTAT),
            ("run/cg/cgroup.controllers", "cpu memory\n"),
            (&format!("run/cg/docker/{id}/memory.max"), "2147483648\n"),
            (&format!("run/cg/docker/{id}/memory.events"), EVENTS),
        ]);
        let at = format!("run/cg/docker/{id}/memory.events");
        assert_eq!(seen(r.path()), (Some(at), Some(2), Some(2 << 30)));

        // A mount whose root is the cgroup itself (a bind mount of it).
        let r = root(&[
            ("proc/self/cgroup", &format!("0::/docker/{id}\n")),
            (
                "proc/self/mountinfo",
                &format!("31 22 0:26 /docker/{id} /sys/fs/cgroup ro - cgroup2 cgroup2 rw\n"),
            ),
            ("sys/fs/cgroup/memory.events", EVENTS),
        ]);
        let at = "sys/fs/cgroup/memory.events".to_string();
        assert_eq!(seen(r.path()), (Some(at), Some(2), None));
    }

    #[test]
    fn cgroup_v1_counts_with_its_memory_controller() {
        // Docker on cgroup v1: each controller is mounted at its own folder,
        // its root the container's cgroup.
        let r = root(&[
            (
                "proc/self/cgroup",
                "12:cpu,cpuacct:/docker/abc\n9:memory:/docker/abc\n1:name=systemd:/docker/abc\n",
            ),
            (
                "proc/self/mountinfo",
                "40 30 0:35 /docker/abc /sys/fs/cgroup/cpu,cpuacct ro - cgroup cgroup rw,cpu,cpuacct\n\
                 41 30 0:36 /docker/abc /sys/fs/cgroup/memory ro shared:9 - cgroup cgroup rw,memory\n",
            ),
            ("proc/vmstat", VMSTAT),
            ("sys/fs/cgroup/memory/memory.limit_in_bytes", "3221225472\n"),
            (
                "sys/fs/cgroup/memory/memory.oom_control",
                "oom_kill_disable 0\nunder_oom 0\noom_kill 5\n",
            ),
        ]);
        let at = "sys/fs/cgroup/memory/memory.oom_control".to_string();
        assert_eq!(seen(r.path()), (Some(at), Some(5), Some(3 << 30)));
    }

    #[test]
    fn the_root_cgroup_counts_the_machine_s_kills() {
        // The root cgroup has no memory.events or memory.max: /proc/vmstat
        // counts, and only physical memory limits.
        let files = [
            ("proc/self/cgroup", "0::/\n"),
            ("proc/self/mountinfo", V2_MOUNT),
            ("proc/vmstat", VMSTAT),
            ("sys/fs/cgroup/cgroup.controllers", "cpu memory\n"),
        ];
        let r = root(&files);
        assert_eq!(seen(r.path()), (Some("proc/vmstat".into()), Some(43), None));
        // Not in the root cgroup, a cgroup without memory.events counts
        // nothing.
        let r = root(&[
            ("proc/self/cgroup", "0::/init.scope\n"),
            ("proc/self/mountinfo", V2_MOUNT),
            ("proc/vmstat", VMSTAT),
            ("sys/fs/cgroup/init.scope/cgroup.procs", "1\n"),
        ]);
        assert_eq!(seen(r.path()), (None, None, None));
    }

    #[test]
    fn no_cgroup_counts_nothing() {
        // No cgroup files at all (as on macOS), or a cgroup with no mount.
        let r = root(&[("proc/vmstat", VMSTAT)]);
        assert_eq!(seen(r.path()), (None, None, None));
        let r = root(&[
            ("proc/self/cgroup", "0::/\n"),
            (
                "proc/self/mountinfo",
                "22 1 0:5 / /proc rw - proc proc rw\n",
            ),
            ("proc/vmstat", VMSTAT),
        ]);
        assert_eq!(seen(r.path()), (None, None, None));
    }

    #[test]
    fn kills_are_counted_from_the_start() {
        let r = root(&[("memory.events", "oom_kill 3\n")]);
        let counter = r.path().join("memory.events");
        let kills = OomKills {
            before: oom_kill(&counter).unwrap(),
            counter: counter.clone(),
        };
        assert_eq!(kills.since(), None);
        std::fs::write(&counter, "oom_kill 5\n").unwrap();
        assert_eq!(kills.since(), Some(2));
        std::fs::remove_file(&counter).unwrap();
        assert_eq!(kills.since(), None);
    }
}
