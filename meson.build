project('magpie',
        version : '1.0.0',
        meson_version : '>= 0.63.0',
        default_options : ['warning_level=2', 'werror=false', ],
)

if build_machine.system() == 'linux'
    subdir('platform-linux' / 'hwdb')
endif
