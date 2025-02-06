use std::sync::OnceLock;

mod memory;
// mod processes;

fn cpu_count() -> usize {
    static CPU_COUNT: OnceLock<usize> = OnceLock::new();

    CPU_COUNT
        .get_or_init(|| {
            let proc_stat = std::fs::read_to_string("/proc/stat").unwrap_or_else(|e| {
                log::error!("Failed to read /proc/stat: {}", e);
                "".to_owned()
            });

            proc_stat
                .lines()
                .map(|l| l.trim())
                .skip_while(|l| !l.starts_with("cpu"))
                .filter(|l| l.starts_with("cpu"))
                .count()
                .max(2)
                - 1
        })
        .clone()
}

fn sys_hz() -> usize {
    static HZ: OnceLock<usize> = OnceLock::new();

    HZ.get_or_init(
        || match nix::unistd::sysconf(nix::unistd::SysconfVar::CLK_TCK) {
            Ok(Some(hz)) => hz as usize,
            Ok(None) => {
                log::error!("Failed to get system hz: sysconf returned None");
                100
            }
            Err(e) => {
                log::error!("Failed to get system hz: {}", e);
                100
            }
        },
    )
        .clone()
}

fn sys_page_size() -> usize {
    static PAGE_SIZE: OnceLock<usize> = OnceLock::new();

    PAGE_SIZE
        .get_or_init(
            || match nix::unistd::sysconf(nix::unistd::SysconfVar::PAGE_SIZE) {
                Ok(Some(size)) => size as usize,
                Ok(None) => {
                    log::error!("Failed to get page size: sysconf returned None");
                    4096
                }
                Err(e) => {
                    log::error!("Failed to get page size: {}", e);
                    4096
                }
            },
        )
        .clone()
}

pub struct DataCacheTypes;
