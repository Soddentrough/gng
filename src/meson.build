cargo_build = custom_target(
    'cargo-build',
    build_by_default : true,
    build_always_stale : true,
    output : 'missioncenter-magpie',
    console : true,
    install : true,
    install_dir : get_option('bindir'),
    command : [
        'env', cargo_env,
        cargo_bin, 'build',
        cargo_opt, '&&', 'cp', meson.project_build_root() / 'src' / build_opt / 'magpie', '@OUTPUT@',
    ]
)
