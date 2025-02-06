project('magpie',
        version : '1.0.0',
        meson_version : '>= 0.63.0',
        default_options : ['warning_level=2', 'werror=false', ],
)

cargo_bin = find_program('cargo')

# Check that the protobuf compiler is available and fail early if not
if get_option('skip-codegen') == false
    find_program('protoc', required : true)
endif

cargo_opt = []
cargo_opt += ['--manifest-path', meson.project_source_root() / 'Cargo.toml']
cargo_opt += ['--target-dir', meson.project_build_root() / 'src']

cargo_env = []
cargo_env += ['CARGO_HOME=' + meson.project_build_root() / 'cargo-home']

cargo_features = []

if get_option('skip-codegen')
    cargo_features += ['skip-codegen']
endif

if cargo_features.length() > 0
    cargo_opt += ['--features=' + ','.join(cargo_features)]
endif

if get_option('buildtype') == 'release'
    cargo_opt += ['--release']
    build_opt = 'release'
else
    build_opt = 'debug'
endif

if build_machine.system() == 'linux'
    subdir('platform-linux')
endif

subdir('src')
