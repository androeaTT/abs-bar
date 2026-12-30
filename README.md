# abs-bar

Статус-бар для Hyprland на Rust: GTK 4, libadwaita, gtk4-layer-shell. Без AGS и Astal.

## Сборка

Arch: `pacman -S rust gtk4 libadwaita gtk4-layer-shell libpulse`, плюс `libcava`.

    cargo build --release   # target/release/abs-bar
    ./setup-run             # собрать, поставить в ~/.local/bin/abs-bar и запустить

CSS и иконки вшиты в бинарник.

## Настройка

Значения по умолчанию лежат в `src/config.rs`. Любое переопределяется переменной окружения без
пересборки; список выводит `abs-bar --help`.

    ABS_BAR_VANCHOR=TOP ABS_BAR_WORKSPACES_RANGE_PER_MONITOR=eDP-1=1-5,DP-1=6-9 abs-bar

Неверное значение бар пропустит и напишет об этом в stderr. `ABS_BAR_ASSETS` указывает на папку со
своими `style.css` и `icons`: они применяются поверх встроенных.

## Меню

Значки сети, звука и WARP открывают каждый своё меню.

**Интернет.** Сверху состояние Ethernet, ниже Wi-Fi: выключатель и сети. Клик подключает к
сохранённой или открытой сети, для новой спрашивает пароль. Если сохранённый пароль не подошёл, там
же вводится другой. Новые сети с 802.1X и WEP так не добавить. Нужен NetworkManager.

**Звук.** Громкость активного устройства (до 153%, риска стоит на 100%), выбор устройства и
громкость каждого приложения. Клик по динамику выключает звук. Нужен PulseAudio или pipewire-pulse.

**WARP.** Режим: `warp`, `warp+doh`, `warp+dot`, `proxy`, `tunnel_only`, `doh`, `dot`.

## Тесты

    cargo test

Нужен `dbus-daemon`. Тесты не трогают рабочую сессию: у них свои сокеты Hyprland, своя шина D-Bus
с поддельным NetworkManager, свой `warp-cli` и свой PipeWire с виртуальными выходами. Без PipeWire тест звука пропускается.

`cargo run --example dump` пишет координаты всех виджетов и снимки окон в `$DUMP_DIR`.
