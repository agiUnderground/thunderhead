//! Port of `backend/internal/execution-engine/concept-space/v1/seed_world.go`.

use crate::*;
use serde_json::{Value, json};

/// A thing of a seed group: id, name, comma-separated aliases, description
/// and parent concept (Go `thing`).
type Thing = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// Adds a concept of the world and its `is-a` edge to its parent when the
/// parent exists (Go `add` closure in `seedTheWorld`).
fn world_add(
    g: &Graph,
    id: &str,
    name: &str,
    desc: &str,
    kind: &str,
    parent: &str,
    alias: &[&str],
) {
    add_concept(g, id, name, desc, kind, &[aliases(alias)]);
    if !parent.is_empty() && has(g, parent) {
        add_edge(g, id, parent, REL_IS_A, 0.95, None);
    }
}

/// Adds the concepts of a group: each thing is a concept of `kind` named by
/// its name and its trimmed comma-separated aliases (the lowercase name is
/// always an alias).
fn world_group(g: &Graph, parent: &str, kind: &str, items: &[Thing]) {
    for &(id, name, alias, desc, _parent) in items {
        let mut al: Vec<String> = Vec::new();
        for a in split_comma(alias) {
            let a = a.trim();
            if !a.is_empty() {
                al.push(a.to_string());
            }
        }
        let lower = name.to_lowercase();
        if al.is_empty() {
            al = vec![lower];
        } else if !list_contains(&al, &lower) {
            al.insert(0, lower);
        }
        let al_refs: Vec<&str> = al.iter().map(|s| s.as_str()).collect();
        world_add(g, id, name, desc, kind, parent, &al_refs);
    }
}

/// seedTheWorld adds the vocabulary a Linux desktop user may draw on: the
/// operating system and its parts, desktop environments and their pieces,
/// programs, files and formats, windows and controls, the network and the
/// hardware, time, and the notions the engine itself thinks in (goals,
/// steps, costs, risks, trust, observers, existence). Each thing is defined
/// by what it is a kind of and a few relations; nothing here says how to do
/// anything on a particular desktop.
pub fn seed_the_world(g: &Graph) {
    let cmd = |from: &str, cmd: &str, p: f64, requires: &str| {
        let mut meta = json!({"cmd": cmd});
        if !requires.is_empty() {
            meta["requires"] = json!(requires);
        }
        add_edge(g, from, "command", REL_DONE_BY, p, Some(meta));
    };
    let add = |id: &str, name: &str, desc: &str, kind: &str, parent: &str, alias: &[&str]| {
        world_add(g, id, name, desc, kind, parent, alias);
    };
    let e = |from: &str, to: &str, relation: &str, p: f64, meta: Option<Value>| {
        add_edge(g, from, to, relation, p, meta);
    };

    // ---- The operating system -------------------------------------------------
    world_group(
        g,
        "linux",
        KIND_DESKTOP,
        &[
        ("os.kernel", "kernel", "", "the core of the operating system that talks to the hardware", ""),
        ("os.driver", "driver", "", "software that makes the operating system able to use a device", ""),
        ("os.module", "kernel module", "", "a piece of the kernel loaded when needed", ""),
        ("os.firmware", "firmware", "", "software inside a device itself", ""),
        ("os.boot", "boot", "booting,startup", "starting the computer and the operating system", ""),
        ("os.bootloader", "bootloader", "boot loader,grub", "the program that starts the operating system", ""),
        ("os.init", "init system", "init,systemd", "the first process of the system, which starts all services", ""),
        ("os.service", "service", "service,daemon,systemd unit", "a program the system runs in the background", ""),
        ("os.display-server", "display server", "display server,x server,x11,xorg,wayland", "the program that shows windows on the screen and gives input to them", ""),
        ("os.display-manager", "display manager", "login manager,lightdm,sddm,gdm", "the program that shows the login screen", ""),
        ("os.compositor", "compositor", "compositor", "the program that draws windows together with effects", ""),
        ("os.window-manager", "window manager", "wm,xfwm4,kwin,mutter,marco,openbox", "the program that places, moves and decorates windows", ""),
        ("os.toolkit", "UI toolkit", "toolkit,gtk,qt,widget toolkit", "the library programs use to draw their controls", ""),
        ("process.pid", "process id", "pid,process number", "the number the system gives a running program", ""),
        ("os.signal", "signal", "signal,kill signal", "a message sent to a process, for example to stop it", ""),
        ("os.parent-process", "parent process", "parent process", "the process that started another one", ""),
        ("os.environment-variable", "environment variable", "environment variable,env var,PATH", "a named value programs read from the system", ""),
        ("os.shell", "shell", "shell,bash,zsh,sh,command interpreter", "the program that reads command lines and runs them", ""),
        ("os.script", "script", "script,shell script,bash script", "a file of commands run in order", ""),
        ("os.console", "console", "console,tty,virtual terminal", "a text terminal of the system itself", ""),
        ("package", "package", "package,deb,rpm,pkg", "an archive that holds a program and what it needs to be installed", ""),
        ("package-manager", "package manager", "package manager,apt,apt-get,dpkg,dnf,yum,pacman,zypper,snap,flatpak,pip,npm,cargo", "the program that installs, removes and updates packages", ""),
        ("package-repository", "repository", "repository,repo,software source,mirror", "the place packages are downloaded from", ""),
        ("os.dependency", "dependency", "dependency,dependencies,requirement", "a package another package needs", ""),
        ("file-system", "file system", "file system,filesystem,disk,drive,volume", "the way files are stored and organized on a disk", ""),
        ("fs.ext4", "ext4", "ext4", "a common Linux file system", ""),
        ("fs.btrfs", "btrfs", "btrfs", "a Linux file system with snapshots", ""),
        ("fs.xfs", "xfs", "xfs", "a Linux file system for large storage", ""),
        ("fs.ntfs", "NTFS", "ntfs,windows file system", "the Windows file system", ""),
        ("fs.fat", "FAT32", "fat32,fat,vfat", "a simple file system used on USB sticks", ""),
        ("os.partition", "partition", "partition,slice", "a part of a disk with its own file system", ""),
        ("os.mount", "mount", "mount,mounted", "making a file system available at a folder", ""),
        ("os.unmount", "unmount", "unmount,eject,safely remove", "making a file system unavailable", ""),
        ("os.fstab", "fstab", "fstab", "the file listing file systems to mount at boot", ""),
        ("os.block-device", "block device", "block device,device file,/dev", "a file that stands for a disk or a partition", ""),
        ("os.inode", "inode", "inode", "the system's record of a file", ""),
        ("symlink", "symbolic link", "symlink,symbolic link,soft link,shortcut", "a file that points to another file", ""),
        ("os.socket", "socket", "socket,unix socket", "a file programs use to talk to each other", ""),
        ("os.pipe", "pipe", "pipe,stdin,stdout,stderr", "a channel one program's output flows into another's input", ""),
        ("config-file", "configuration file", "configuration file,config file,conf,settings file,rc file", "a file holding a program's settings", ""),
        ("log-file", "log file", "log file,log,logs,journal", "a file recording what a program or the system did", ""),
        ("os.cron-job", "cron job", "cron job,cron,timer,scheduled task", "a command run at set times", ""),
        ("os.hostname", "hostname", "hostname,computer name", "the name of the computer on the network", ""),
        ("os.user", "user", "user,account,user account,username", "a person's identity on the system", ""),
        ("os.root-user", "root", "root,root user,superuser,administrator", "the user allowed to do anything on the system", ""),
        ("os.sudo", "sudo", "sudo,run as root,administrator rights,elevated", "running a command with the administrator's rights", ""),
        ("os.group", "group", "group,user group", "a set of users sharing permissions", ""),
        ("os.permission", "permissions", "permissions,file permissions,rights,access rights,mode", "who may read, write or run a file", ""),
        ("os.owner", "owner", "owner,file owner", "the user a file belongs to", ""),
        ],
    );
    add("os.process", "process", "a program being executed", KIND_DESKTOP, "program", &["process", "processes", "running program"]);
    add("os.thread", "thread", "a line of execution inside a process", KIND_DESKTOP, "os.process", &["thread", "threads"]);
    add("os.task", "task", "a unit of work, for a person or a computer", KIND_ABSTRACT, "action", &["task", "tasks", "job", "chore", "todo"]);

    world_group(
        g,
        "folder",
        KIND_DESKTOP,
        &[
        ("dir.root", "root directory", "root directory,/,filesystem root", "the top folder of everything", ""),
        ("dir.home", "home directory", "home directory,home folder,~,home", "the user's own folder", ""),
        ("dir.etc", "/etc", "/etc,etc,configuration directory", "where system configuration files live", ""),
        ("dir.var", "/var", "/var,var,variable data", "where changing data such as logs live", ""),
        ("dir.tmp", "/tmp", "/tmp,tmp,temporary directory,temp", "where temporary files live", ""),
        ("dir.usr", "/usr", "/usr,usr", "where installed programs and their files live", ""),
        ("dir.bin", "/bin", "/bin,bin", "where essential programs live", ""),
        ("dir.opt", "/opt", "/opt,opt", "where large add-on programs live", ""),
        ("dir.media", "/media", "/media,media", "where removable disks are mounted", ""),
        ("dir.mnt", "/mnt", "/mnt,mnt", "where disks are mounted by hand", ""),
        ("dir.proc", "/proc", "/proc,proc", "a virtual folder showing running processes", ""),
        ("dir.sys", "/sys", "/sys,sys", "a virtual folder showing devices and the kernel", ""),
        ("dir.dev", "/dev", "/dev,dev", "a virtual folder of device files", ""),
        ],
    );
    // ---- The hardware --------------------------------------------------------
    world_group(
        g,
        "computer",
        KIND_DESKTOP,
        &[
        ("hw.cpu", "processor", "cpu,processor,microprocessor,core,cores", "the part that computes", ""),
        ("hw.gpu", "graphics card", "gpu,graphics card,video card,graphics adapter", "the part that draws", ""),
        ("hw.ram", "memory", "ram,memory,main memory,dimms", "the working memory of the computer", ""),
        ("hw.swap", "swap", "swap,swap space,page file", "disk space used as memory", ""),
        ("hw.disk", "hard disk", "hard disk,hard drive,ssd,solid state drive,storage,nvme,hdd", "where files are kept", ""),
        ("hw.monitor", "monitor", "monitor,screen,display,panel,lcd", "what shows the image", ""),
        ("hw.resolution", "resolution", "resolution,pixel count,dpi,pixels", "how many pixels the screen has", ""),
        ("hw.refresh-rate", "refresh rate", "refresh rate,hertz,hz,frame rate,fps", "how often the screen redraws per second", ""),
        ("hw.keyboard", "physical keyboard", "physical keyboard,keypad", "the keys a person types on", ""),
        ("hw.keyboard-layout", "keyboard layout", "keyboard layout,layout,us,international", "which letter each key types", ""),
        ("hw.mouse", "physical mouse", "physical mouse,mice", "the device that moves the pointer and clicks", ""),
        ("hw.touchpad", "touchpad", "touchpad,trackpad", "the flat surface that replaces a mouse", ""),
        ("hw.printer", "printer", "printer", "the device that prints on paper", ""),
        ("hw.scanner", "scanner", "scanner", "the device that reads paper into images", ""),
        ("hw.usb", "USB port", "usb,usb port,usb stick,flash drive,thumb drive", "the socket devices plug into", ""),
        ("hw.camera", "webcam", "webcam,camera", "the camera on the computer", ""),
        ("hw.microphone", "microphone", "microphone,mic", "the device that records sound", ""),
        ("hw.speakers", "speakers", "speakers,speaker,audio output,sound output", "the devices that play sound", ""),
        ("hw.headphones", "headphones", "headphones,headset,earphones", "the devices a person listens with", ""),
        ("hw.battery", "battery", "battery,power battery", "the stored power of a laptop", ""),
        ("hw.power-supply", "power supply", "power supply,psu,charger", "what feeds the computer with power", ""),
        ("hw.motherboard", "motherboard", "motherboard,mainboard,logic board", "the board the parts sit on", ""),
        ("hw.fan", "fan", "fan,cooling,cooler", "what keeps the computer cool", ""),
        ("hw.router", "router", "router,wifi router,access point", "the device that connects the computer to the network", ""),
        ("hw.server", "server", "server,host,machine", "a computer that serves others", ""),
        ],
    );

    // ---- The network ---------------------------------------------------------
    world_group(
        g,
        "network",
        KIND_ABSTRACT,
        &[
        ("net.ip", "IP address", "ip,ip address,address", "a computer's number on a network", ""),
        ("net.dns", "DNS", "dns,domain name system,name server,resolver", "the service that turns names into addresses", ""),
        ("net.gateway", "gateway", "gateway,default route", "where packets leave the local network", ""),
        ("net.interface", "network interface", "network interface,interface,ethernet,wlan,nic", "a connection point to a network", ""),
        ("net.wifi", "Wi-Fi", "wifi,wi-fi,wireless,wlan", "wireless networking", ""),
        ("net.ethernet", "ethernet", "ethernet,lan,cable,wired", "wired networking", ""),
        ("net.bluetooth", "Bluetooth", "bluetooth,bt", "short-range wireless", ""),
        ("net.vpn", "VPN", "vpn,virtual private network,tunnel", "a private connection through a public network", ""),
        ("net.firewall", "firewall", "firewall,ufw,iptables,firewalld,nftables", "what decides which network traffic is allowed", ""),
        ("net.ssh", "SSH", "ssh,secure shell,remote shell", "a secure command line to another computer", ""),
        ("net.scp", "SCP", "scp,sftp,secure copy", "copying files over SSH", ""),
        ("net.rsync", "rsync", "rsync,sync", "copying only what changed", ""),
        ("net.ftp", "FTP", "ftp,file transfer protocol", "an old way to transfer files", ""),
        ("net.http", "HTTP", "http,web protocol", "the protocol of the web", ""),
        ("net.https", "HTTPS", "https,secure http,ssl,tls", "encrypted HTTP", ""),
        ("net.url", "URL", "url,web address,address,link address", "where something is on the web", ""),
        ("net.domain", "domain", "domain,domain name,hostname,site name", "a name on the internet", ""),
        ("net.port", "port", "port,tcp port,socket", "a numbered channel of a computer's network connection", ""),
        ("net.localhost", "localhost", "localhost,127.0.0.1,local machine", "the computer itself, as a network address", ""),
        ("net.proxy", "proxy", "proxy,proxy server", "a go-between for network requests", ""),
        ("net.download", "download", "download,downloading,get,fetch", "bringing a file from another computer", ""),
        ("net.upload", "upload", "upload,uploading,send,put", "sending a file to another computer", ""),
        ("net.bandwidth", "bandwidth", "bandwidth,speed,throughput,megabits", "how much data can move per second", ""),
        ("net.latency", "latency", "latency,ping,delay,round trip", "how long a network answer takes", ""),
        ("net.connection", "connection", "connection,connected,online,link", "an established network link", ""),
        ("net.disconnection", "disconnection", "disconnection,offline,dropped,lost connection", "a network link that ended", ""),
        ],
    );
    add("network", "network", "computers connected to each other", KIND_ABSTRACT, "not-physical", &["network", "internet", "web", "net"]);

    // ---- Desktop environments and their parts ----------------------------------
    world_group(
        g,
        "desktop-environment",
        KIND_DESKTOP,
        &[
        ("de.kde", "KDE Plasma", "kde,plasma,kde plasma,plasma desktop", "a desktop environment made with Qt", ""),
        ("de.gnome", "GNOME", "gnome,gnome shell", "a desktop environment made with GTK", ""),
        ("de.cinnamon", "Cinnamon", "cinnamon", "a desktop environment derived from GNOME", ""),
        ("de.mate", "MATE", "mate", "a desktop environment continuing GNOME 2", ""),
        ("de.lxqt", "LXQt", "lxqt,lxde", "a light desktop environment made with Qt", ""),
        ("de.budgie", "Budgie", "budgie", "a desktop environment made with GTK", ""),
        ("de.unity", "Unity", "unity", "a desktop environment with a launcher on the left", ""),
        ("de.pantheon", "Pantheon", "pantheon,elementary", "the desktop of elementary OS", ""),
        ("de.plasmashell", "Plasma shell", "plasmashell,plasma shell", "the program that draws the KDE desktop and panels", ""),
        ("de.kicker", "KDE application launcher", "kicker,application launcher,kde menu,app launcher,start menu", "KDE's applications menu button", ""),
        ("de.krunner", "KRunner", "krunner,kde runner", "KDE's command and search field", ""),
        ("de.activities", "activities", "activities,activity", "KDE's separate desktop spaces with their own windows", ""),
        ("de.plasmoid", "widget", "widget,plasmoid,plasma widget,applet,desktop widget", "a small program on the desktop or a panel", ""),
        ("de.gnome-shell", "GNOME Shell", "gnome shell,shell", "the program that draws the GNOME desktop", ""),
        ("de.overview", "overview", "overview,activities overview,app grid,show applications", "GNOME's view of all windows and applications", ""),
        ("de.dash", "dash", "dash,gnome dash,dock,favorites", "GNOME's row of favorite programs", ""),
        ("de.extension", "extension", "extension,gnome extension,plugin,add-on,addon", "a modification to the desktop shell", ""),
        ("de.xfwm4", "Xfwm", "xfwm4,xfwm,xfce window manager", "Xfce's window manager", ""),
        ("de.xfce4-panel", "Xfce panel", "xfce panel,xfce4-panel,panel", "Xfce's panel", ""),
        ("de.whisker-menu", "whisker menu", "whisker menu,whisker,applications menu", "Xfce's applications menu with a search field", ""),
        ("de.xfdesktop", "Xfdesktop", "xfdesktop,xfce desktop", "Xfce's desktop with icons and wallpaper", ""),
        ("de.xfconf", "xfconf", "xfconf,xfconf-query,xfce settings store", "Xfce's settings store", ""),
        ("de.gsettings", "gsettings", "gsettings,dconf,gsettings schemas", "GNOME's settings store", ""),
        ("de.kconfig", "kconfig", "kconfig,kwriteconfig5,kwriteconfig6", "KDE's settings store", ""),
        ("de.workspace-switcher", "workspace switcher", "workspace switcher,pager,virtual desktop switcher", "the control that switches virtual desktops", ""),
        ("de.show-desktop", "show desktop button", "show desktop button,show desktop", "the button that hides all windows", ""),
        ("de.app-grid", "applications grid", "applications grid,app grid,all apps,all applications", "a grid of every installed program", ""),
        ("de.hot-corner", "hot corner", "hot corner,corner action", "an action triggered by pushing the pointer into a screen corner", ""),
        ("de.gesture", "gesture", "gesture,touchpad gesture,swipe", "an input made by moving fingers on a touchpad", ""),
        ("de.dark-mode", "dark mode", "dark mode,dark theme,night mode,light mode,light theme", "the overall look of the desktop: dark or light", ""),
        ("de.accent-color", "accent color", "accent color,highlight color,theme color,selection color", "the color the desktop uses for highlights", ""),
        ("de.wallpaper-slideshow", "wallpaper slideshow", "wallpaper slideshow,rotating wallpaper,changing wallpaper", "a wallpaper that changes by itself", ""),
        ("de.screensaver", "screensaver", "screensaver,screen saver", "an image shown when the computer is idle", ""),
        ("de.lock-screen", "lock screen", "lock screen,lockscreen,login screen,greeter", "the screen asking for a password", ""),
        ("de.theme", "theme", "theme,look and feel,appearance,visual style,style", "how the desktop and its controls look", ""),
        ("de.icon-theme", "icon theme", "icon theme,icons", "the set of icons the desktop uses", ""),
        ("de.cursor-theme", "cursor theme", "cursor theme,pointer theme,mouse theme", "how the pointer looks", ""),
        ("de.font", "font", "font,typeface,font size,text size", "the way text looks", ""),
        ("de.scaling", "scaling", "scaling,display scaling,dpi scaling,ui scale", "how large everything is drawn", ""),
        ("de.multi-monitor", "multiple monitors", "multiple monitors,dual monitor,second screen,external display,display arrangement", "using more than one screen", ""),
        ("de.night-light", "night light", "night light,night shift,blue light filter,f.lux", "making the screen warmer in the evening", ""),
        ("de.settings", "settings", "settings,preferences,configuration,system settings,control center,settings manager", "where the desktop and its programs are configured", ""),
        ],
    );
    // The lock screen is a salient surface with its own probers: the locker
    // program's window (x11.env) and its look (pixel.lock-screen). The seed
    // that declared it ran before this concept existed, so it is wired here.
    // The lock screen is a salient surface with its own probers: the locker
    // program's window (x11.env) and its look (pixel.lock-screen). The seed
    // that declared it ran before this concept existed, so it is wired here.
    with_concept(g, "de.lock-screen", |c| {
        for pid in ["x11.env", "pixel.lock-screen"] {
            if !list_contains(&c.probers, pid) {
                c.probers.push(pid.to_string());
            }
        }
        c.salient = true;
        c.prior = 0.65;
        c.false_positive = 0.08;
        c.taskable = true;
        for a in ["locked screen", "unlock screen", "password prompt"] {
            if !list_contains(&c.aliases, a) {
                c.aliases.push(a.to_string());
            }
        }
    });
    for (id, parent) in [
        ("de.kde", "kde"),
        ("de.gnome", "gnome"),
        ("de.xfce4-panel", "xfce"),
        ("de.xfwm4", "xfce"),
        ("de.whisker-menu", "xfce"),
        ("de.xfdesktop", "xfce"),
        ("de.plasmashell", "kde"),
        ("de.kicker", "kde"),
        ("de.krunner", "kde"),
        ("de.gnome-shell", "gnome"),
        ("de.overview", "gnome"),
        ("de.dash", "gnome"),
    ] {
        if has(g, id) {
            e(id, parent, REL_IS_A, 0.95, None);
        }
    }
    let des = [
        ("cinnamon", "Cinnamon", "cinnamon"),
        ("mate", "MATE", "mate"),
        ("lxqt", "LXQt", "lxqt"),
        ("budgie", "Budgie", "budgie"),
        ("pantheon", "Pantheon", "pantheon,elementary"),
        ("unity", "Unity", "unity"),
    ];
    for &(id, name, alias) in &des {
        add(
            id,
            name,
            "a desktop environment",
            KIND_DESKTOP,
            "desktop-environment",
            &split_comma(alias),
        );
        e(id, "linux", REL_REQUIRES, 0.95, None);
    }

    // ---- Programs --------------------------------------------------------------
    let programs = [
        ("app.firefox", "Firefox", "firefox,mozilla", "web-page"),
        ("app.chromium", "Chromium", "chromium,chromium browser,chromium-browser,brave,edge,vivaldi,opera", "web-page"),
        ("app.google-chrome", "Google Chrome", "chrome,google chrome,google-chrome", "web-page"),
        ("app.epiphany", "GNOME Web", "epiphany,gnome web", "web-page"),
        ("app.falkon", "Falkon", "falkon,konqueror", "web-page"),
        ("app.konsole", "Konsole", "konsole", "command"),
        ("app.gnome-terminal", "GNOME Terminal", "gnome terminal,gnome-terminal", "command"),
        ("app.xfce4-terminal", "Xfce Terminal", "xfce terminal,xfce4-terminal", "command"),
        ("app.xterm", "xterm", "xterm", "command"),
        ("app.alacritty", "Alacritty", "alacritty", "command"),
        ("app.kitty", "kitty", "kitty", "command"),
        ("app.tilix", "Tilix", "tilix", "command"),
        ("app.terminator", "Terminator", "terminator", "command"),
        ("app.dolphin", "Dolphin", "dolphin", "folder"),
        ("app.nautilus", "Nautilus", "nautilus,files,gnome files", "folder"),
        ("app.thunar", "Thunar", "thunar", "folder"),
        ("app.nemo", "Nemo", "nemo", "folder"),
        ("app.caja", "Caja", "caja", "folder"),
        ("app.pcmanfm", "PCManFM", "pcmanfm", "folder"),
        ("app.ranger", "ranger", "ranger,mc,midnight commander", "folder"),
        ("app.kate", "Kate", "kate,kwrite", "file.text"),
        ("app.gedit", "gedit", "gedit,gnome text editor,text editor", "file.text"),
        ("app.mousepad", "Mousepad", "mousepad", "file.text"),
        ("app.xed", "xed", "xed", "file.text"),
        ("app.vim", "Vim", "vim,vi", "file.text"),
        ("app.neovim", "Neovim", "neovim,nvim", "file.text"),
        ("app.nano", "nano", "nano", "file.text"),
        ("app.emacs", "Emacs", "emacs", "file.text"),
        ("app.htop", "htop", "htop,btop", "os.process"),
        ("app.vscode", "VS Code", "vscode,visual studio code,code,code-oss,vscodium,codium", "file.text"),
        ("app.intellij", "IntelliJ IDEA", "intellij,idea,pycharm,clion,rustRover", "file.text"),
        ("app.libreoffice-writer", "LibreOffice Writer", "libreoffice writer,writer,libreoffice,word processor,office", "file.text"),
        ("app.libreoffice-calc", "LibreOffice Calc", "libreoffice calc,calc,libreoffice spreadsheet,spreadsheet,excel,onlyoffice", "file.spreadsheet"),
        ("app.libreoffice-impress", "LibreOffice Impress", "libreoffice impress,impress,presentation,slides,powerpoint", "file.presentation"),
        ("app.thunderbird", "Thunderbird", "thunderbird,email client,mail,mail reader,evolution,kmail,geary", "email"),
        ("app.vlc", "VLC", "vlc,vlc media player", "file.video"),
        ("app.mpv", "mpv", "mpv", "file.video"),
        ("app.totem", "Videos", "totem,videos,gnome videos,celluloid,parole", "file.video"),
        ("app.rhythmbox", "Rhythmbox", "rhythmbox,music player,audio player,lollypop,audacious,elisa,clementine", "file.audio"),
        ("app.spotify", "Spotify", "spotify", "file.audio"),
        ("app.gimp", "GIMP", "gimp,image editor,photo editor,photoshop", "file.image"),
        ("app.inkscape", "Inkscape", "inkscape,vector editor,illustrator", "file.image"),
        ("app.krita", "Krita", "krita,drawing,painting program", "file.image"),
        ("app.digikam", "digiKam", "digikam,photo manager,shotwell", "file.image"),
        ("app.ristretto", "Ristretto", "ristretto,image viewer,photo viewer,picture viewer,eog,eye of gnome,gwenview,gthumb", "file.image"),
        ("app.okular", "Okular", "okular,evince,document viewer,pdf viewer,atril,xreader", "file.pdf"),
        ("app.kdenlive", "Kdenlive", "kdenlive,video editor,openshot", "file.video"),
        ("app.blender", "Blender", "blender,3d modeling", "file.video"),
        ("app.audacity", "Audacity", "audacity,audio editor,sound editor", "file.audio"),
        ("app.file-roller", "Archive Manager", "archive manager,file roller,ark,xarchiver,engrampa,zip tool", "file.archive"),
        ("app.system-monitor", "System Monitor", "system monitor,task manager,process viewer,resource monitor,ksysguard,gnome system monitor", "os.process"),
        ("app.disks", "Disks", "disks,gnome disks,gparted,partition editor,disk utility", "file-system"),
        ("app.disk-usage", "Disk Usage Analyzer", "disk usage,baobab,filelight,storage usage", "file-system"),
        ("app.software", "Software", "software,software center,software manager,discover,gnome software,snap store,flathub,app store", "package"),
        ("app.synaptic", "Synaptic", "synaptic,package manager gui,muon", "package"),
        ("app.calculator", "calculator", "calculator,gnome calculator,kcalc,galculator,xcalc", "number"),
        ("app.calendar", "calendar", "calendar,gnome calendar,kalendar,orage,clock app", "time"),
        ("app.notes", "Notes", "notes,gnome notes,xpad,sticky notes,notebook,journal", "file.text"),
        ("app.screenshot", "Screenshot", "screenshot tool,gnome screenshot,spectacle,flameshot,xfce4-screenshooter,screen capture", "file.image"),
        ("app.record", "Screen recorder", "screen recorder,record screen,screencast,obs,kazam,simplescreenrecorder", "file.video"),
        ("app.remote-desktop", "Remote desktop", "remote desktop,remmina,rdp,vnc,screen sharing", "desktop"),
        ("app.settings", "Settings", "settings,preferences,configuration,system settings,control center,settings manager,gnome control center,systemsettings,xfce4-settings", "config-file"),
        ("app.help", "Help", "help,documentation,manual,man pages,gnome help,kde help", "information"),
        ("app.files-search", "File search", "file search,search files,find files,tracker,locate,fsearch,catfish,kfind,gnome search", "file"),
        ("app.terminal-file-manager", "Midnight Commander", "midnight commander,mc", "folder"),
    ];
    // Docker: the program (the engine that builds and runs containers) is
    // its own thing, not the container concept it runs — "install docker"
    // asks for the program.
    add(
        "app.docker",
        "Docker",
        "the container engine: builds and runs containers",
        KIND_SOFTWARE,
        "program",
        &["docker", "docker engine", "docker ce", "docker desktop"],
    );
    e("app.docker", "docker.container", REL_CAUSES, 0.8, None);
    for &(id, name, alias, shown) in &programs {
        add(
            id,
            name,
            "a program",
            KIND_SOFTWARE,
            "program",
            &split_comma(alias),
        );
        if !shown.is_empty() && has(g, shown) {
            e(id, shown, REL_SHOWS, 0.9, None);
        }
        e(id, "desktop.window", REL_EXPECT, 0.8, Some(json!({"after": ["act.open"], "minMs": 300, "maxMs": 8000})));
    }
    let cmds: [(&str, &[(&str, f64, &str)]); 45] = [
        ("app.firefox", &[("firefox", 0.7, ""), ("firefox-esr", 0.4, "")]),
        ("app.chromium", &[("chromium", 0.6, ""), ("chromium-browser", 0.5, ""), ("brave-browser", 0.2, "")]),
        ("app.google-chrome", &[("google-chrome", 0.7, ""), ("google-chrome-stable", 0.5, "")]),
        ("app.docker", &[("docker", 0.8, "")]),
        ("app.konsole", &[("konsole", 0.8, "kde")]),
        ("app.gnome-terminal", &[("gnome-terminal", 0.8, "gnome")]),
        ("app.dolphin", &[("dolphin", 0.8, "kde")]),
        ("app.nautilus", &[("nautilus", 0.8, "gnome")]),
        ("app.thunar", &[("thunar", 0.8, "xfce")]),
        ("app.kate", &[("kate", 0.7, "kde")]),
        ("app.gedit", &[("gedit", 0.7, "gnome")]),
        ("app.mousepad", &[("mousepad", 0.7, "xfce")]),
        ("app.vim", &[("vim", 0.3, "")]),
        ("app.neovim", &[("nvim", 0.7, ""), ("neovim", 0.5, "")]),
        ("app.nano", &[("nano", 0.3, "")]),
        ("app.htop", &[("htop", 0.7, ""), ("btop", 0.5, "")]),
        ("app.vscode", &[("code", 0.5, ""), ("codium", 0.2, "")]),
        ("app.libreoffice-writer", &[("libreoffice --writer", 0.6, "")]),
        ("app.libreoffice-calc", &[("libreoffice --calc", 0.6, "")]),
        ("app.libreoffice-impress", &[("libreoffice --impress", 0.6, "")]),
        ("app.thunderbird", &[("thunderbird", 0.6, ""), ("evolution", 0.3, "gnome"), ("kmail", 0.3, "kde"), ("geary", 0.3, "gnome")]),
        ("app.vlc", &[("vlc", 0.6, "")]),
        ("app.mpv", &[("mpv", 0.5, "")]),
        ("app.totem", &[("totem", 0.5, "gnome"), ("celluloid", 0.4, ""), ("parole", 0.5, "xfce")]),
        ("app.rhythmbox", &[("rhythmbox", 0.5, "gnome"), ("audacious", 0.4, ""), ("elisa", 0.4, "kde"), ("lollypop", 0.3, "gnome")]),
        ("app.gimp", &[("gimp", 0.6, "")]),
        ("app.inkscape", &[("inkscape", 0.5, "")]),
        ("app.krita", &[("krita", 0.5, "")]),
        ("app.ristretto", &[("ristretto", 0.7, "xfce"), ("eog", 0.7, "gnome"), ("gwenview", 0.7, "kde"), ("gthumb", 0.3, "gnome")]),
        ("app.okular", &[("okular", 0.7, "kde"), ("evince", 0.7, "gnome"), ("atril", 0.6, "mate"), ("xreader", 0.4, "")]),
        ("app.audacity", &[("audacity", 0.6, "")]),
        ("app.file-roller", &[("file-roller", 0.7, "gnome"), ("ark", 0.7, "kde"), ("xarchiver", 0.6, "xfce"), ("engrampa", 0.6, "mate")]),
        ("app.system-monitor", &[("gnome-system-monitor", 0.7, "gnome"), ("plasma-systemmonitor", 0.6, "kde"), ("xfce4-taskmanager", 0.6, "xfce")]),
        ("app.disks", &[("gnome-disks", 0.7, "gnome"), ("partitionmanager", 0.5, "kde"), ("gparted", 0.5, "")]),
        ("app.disk-usage", &[("baobab", 0.6, "gnome"), ("filelight", 0.4, "kde"), ("qdirstat", 0.3, "")]),
        ("app.software", &[("gnome-software", 0.7, "gnome"), ("plasma-discover", 0.7, "kde")]),
        ("app.synaptic", &[("synaptic", 0.6, ""), ("muon", 0.3, "kde")]),
        ("app.calculator", &[("gnome-calculator", 0.6, "gnome"), ("kcalc", 0.6, "kde"), ("galculator", 0.5, "xfce"), ("xcalc", 0.3, "")]),
        ("app.calendar", &[("gnome-calendar", 0.6, "gnome"), ("kalendar", 0.4, "kde"), ("orage", 0.5, "xfce")]),
        ("app.notes", &[("gnome-notes", 0.5, "gnome"), ("xpad", 0.5, "xfce"), ("kjots", 0.2, "")]),
        ("app.screenshot", &[("gnome-screenshot", 0.6, "gnome"), ("spectacle", 0.6, "kde"), ("xfce4-screenshooter", 0.6, "xfce"), ("flameshot", 0.4, "")]),
        ("app.record", &[("obs", 0.5, ""), ("kazam", 0.3, "gnome"), ("simplescreenrecorder", 0.3, "")]),
        ("app.remote-desktop", &[("remmina", 0.6, "")]),
        ("app.help", &[("gnome-help", 0.5, "gnome"), ("khelpcenter", 0.4, "kde")]),
        ("app.files-search", &[("catfish", 0.4, "xfce"), ("kfind", 0.4, "kde"), ("fsearch", 0.3, "")]),

    ];
    for (id, cs) in cmds {
        for &(c_cmd, p, req) in cs {
            let mut meta = json!({"cmd": c_cmd});
            if !req.is_empty() {
                meta["requires"] = json!(req);
            }
            e(id, "command", REL_DONE_BY, p, Some(meta));
        }
    }

    // A distribution's "firefox" package can be only a wrapper: Ubuntu's is a
    // snap stub that cannot run without snapd (a container has none) and
    // exits with "requires the firefox snap to be installed". The program's
    // own release archive is the way that really puts it on the computer:
    // the runtime libraries it needs from the package manager, its archive
    // downloaded, unpacked into /opt and the binary linked into PATH.
    // Preferred over the distribution's package: it is the way that works on
    // every distribution (see installWays).
    let firefox_release = "https://download.mozilla.org/?product=firefox-latest-ssl&os=linux64&lang=en-US";
    e("app.firefox", "command", REL_DONE_BY, 0.13, Some(json!({ "action": "act.install", "cmd": (["DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends aria2 ", "libasound2t64 libdbus-glib-1-2 libgtk-3-0t64 libx11-xcb1 libxtst6 libxrandr2 libxcomposite1 ", "libxdamage1 libxfixes3 libxcb-shm0 libxcb-xinput0 libxcb-icccm4 libxcb-image0 libxcb-render-util0 ", "libxcb-shape0 libxcb-keysyms1 libxcb-xkb1 libxkbcommon-x11-0 && ", "(aria2c -q -x 8 -s 8 -c --allow-overwrite=true --file-allocation=none -d /tmp -o firefox.tar.xz '", firefox_release, "' || ", "{downloader} -fsSL -o /tmp/firefox.tar.xz '", firefox_release, "') && ", "tar -xJf /tmp/firefox.tar.xz -C /opt && ln -sf /opt/firefox/firefox /usr/local/bin/firefox"].concat()), "note": "the program's own release archive: fetched over several connections at once (aria2c; curl when it is not there — one connection to the CDN is a tenth of the speed), unpacked into /opt and linked into PATH (the distribution's package may be only a snap wrapper)", })));
    // Chromium is not distributed the same way on every distribution:
    // Ubuntu's chromium-browser is only a snap wrapper that cannot run
    // without snapd (a container has none) and Ubuntu has no real chromium
    // package. On Ubuntu the real Chromium is the Chromium project's own
    // continuous Linux build (chromium-browser-snapshots, unpacked into /opt
    // and linked as `chromium`); Debian, Fedora, Arch and openSUSE package
    // their own real chromium. Chrome is a different browser
    // (app.google-chrome), installed only when the request names Chrome.
    let chrome_deb = "https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb";
    let chrome_rpm = "https://dl.google.com/linux/direct/google-chrome-stable_current_x86_64.rpm";
    let chromium_snapshots = "https://storage.googleapis.com/chromium-browser-snapshots/Linux_x64";
    e("app.chromium", "command", REL_DONE_BY, 0.24, Some(json!({ "action":   "act.install", "requires": "distro.ubuntu", "cmd": (["DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends ca-certificates curl unzip ", "libnss3 libnspr4 libatk1.0-0t64 libatk-bridge2.0-0t64 libcups2t64 libdrm2 libxkbcommon0 libxcomposite1 libxdamage1 ", "libxfixes3 libxrandr2 libgbm1 libasound2t64 libpango-1.0-0 libcairo2 libx11-xcb1 libxcb-dri3-0 libvulkan1 fonts-liberation && ", "r=$(curl -fsSL ", chromium_snapshots, "/LAST_CHANGE | tail -c 20 | tr -dc 0-9) && ", "curl -fsSL -o /tmp/c.zip ", chromium_snapshots, "/$r/chrome-linux.zip && rm -rf /opt/chromium && mkdir -p /opt/chromium && ", "unzip -q -o /tmp/c.zip -d /opt/chromium && ln -sf /opt/chromium/chrome-linux/chrome /usr/local/bin/chromium && rm -f /tmp/c.zip"].concat()), "note": "the official Chromium build (chromium-browser-snapshots, the Chromium project's own continuous Linux build): Ubuntu's chromium-browser is only a snap wrapper, this installs Chromium's runtime libraries, downloads the official Chromium zip, unpacks it into /opt/chromium and links `chromium` into PATH", })));
    e("app.chromium", "command", REL_DONE_BY, 0.18, Some(json!({ "action":   "act.install", "requires": "distro.debian", "cmd":      "{installer} install -y --no-install-recommends chromium", "note":     "the distribution's chromium package (a real package on Debian; on Ubuntu this name is the chromium-browser snap wrapper, which installs nothing and is skipped)", })));
    e("app.chromium", "command", REL_DONE_BY, 0.20, Some(json!({ "action":   "act.install", "requires": "distro.fedora", "cmd":      "{installer} install -y chromium", "note":     "Fedora's chromium package is the real browser", })));
    e("app.chromium", "command", REL_DONE_BY, 0.20, Some(json!({ "action":   "act.install", "requires": "distro.arch", "cmd":      "{installer} -S --noconfirm chromium", "note":     "Arch's chromium package is the real browser", })));
    e("app.chromium", "command", REL_DONE_BY, 0.20, Some(json!({ "action":   "act.install", "requires": "distro.opensuse", "cmd":      "{installer} --non-interactive install -y chromium", "note":     "openSUSE's chromium package is the real browser", })));
    // Google Chrome: its own browser, installed only when Chrome is asked
    // for — the official .deb (Debian family) or .rpm (Fedora / openSUSE).
    e("app.google-chrome", "command", REL_DONE_BY, 0.22, Some(json!({ "action":   "act.install", "requires": "distro.debian", "cmd": (["DEBIAN_FRONTEND=noninteractive {installer} install -y --no-install-recommends ca-certificates curl && ", "curl -fsSL -o /tmp/g.deb ", chrome_deb, " && ", "DEBIAN_FRONTEND=noninteractive {installer} install -y /tmp/g.deb && rm -f /tmp/g.deb"].concat()), "note": "the official Google Chrome .deb: installed with its dependencies, /usr/bin/google-chrome on PATH", })));
    e("app.google-chrome", "command", REL_DONE_BY, 0.22, Some(json!({ "action":   "act.install", "requires": "distro.fedora", "cmd":      (["{installer} install -y ", chrome_rpm].concat()), "note":     "the official Google Chrome .rpm", })));
    e("app.google-chrome", "command", REL_DONE_BY, 0.22, Some(json!({ "action":   "act.install", "requires": "distro.opensuse", "cmd":      (["{installer} --non-interactive install -y ", chrome_rpm].concat()), "note":     "the official Google Chrome .rpm", })));

    // ---- Files and formats -----------------------------------------------------
    let formats = [
        ("file.text", "text file", "text file,txt,plain text,document,note,readme", "desktop.text-editor"),
        ("file.markdown", "Markdown", "markdown,md", "desktop.text-editor"),
        ("file.pdf", "PDF", "pdf,adobe pdf,e-book", "app.okular"),
        ("file.docx", "Word document", "docx,doc,word document,office document", "app.libreoffice-writer"),
        ("file.odt", "ODT document", "odt,open document", "app.libreoffice-writer"),
        ("file.spreadsheet", "spreadsheet", "spreadsheet,xlsx,xls,ods,csv file,excel file", "app.libreoffice-calc"),
        ("file.presentation", "presentation", "presentation,pptx,ppt,odp,slides", "app.libreoffice-impress"),
        ("file.json", "JSON", "json,json file,json data", "desktop.text-editor"),
        ("file.xml", "XML", "xml,xml file", "desktop.text-editor"),
        ("file.yaml", "YAML", "yaml,yml", "desktop.text-editor"),
        ("file.html", "HTML", "html,web page file,webpage", "desktop.web-browser"),
        ("file.css", "CSS", "css,stylesheet,style sheet", "desktop.text-editor"),
        ("file.code", "source code", "source code,code,script file,program source,py,js,ts,go,c,cpp,rs,java,rb,php,sh file", "desktop.text-editor"),
        ("file.image", "image", "image,picture,photo,png,jpg,jpeg,gif,svg,webp,bmp,drawing", "app.ristretto"),
        ("file.audio", "audio", "audio,music,song,mp3,wav,ogg,flac,sound,track", "app.rhythmbox"),
        ("file.video", "video", "video,movie,film,mp4,mkv,avi,webm,clip,recording", "app.vlc"),
        ("file.archive", "archive", "archive,zip,tar,tarball,tarballs,gz,bz2,xz,7z,rar,compressed file,bundle", "app.file-roller"),
        ("file.iso", "disk image", "iso,disk image,image file", "app.file-roller"),
        ("file.package", "package file", "deb,rpm,pkg,appimage,flatpakref,snap file,installer", "package-manager"),
        ("file.desktop", "desktop entry", "desktop file,.desktop,launcher file,menu entry file", "desktop.launcher"),
        ("file.service", "service file", "service file,systemd unit,unit file", "os.service"),
        ("file.log", "log", "log,log file,logs", "desktop.text-editor"),
        ("file.config", "configuration", "config,configuration,conf,ini,dotfile,rc", "desktop.text-editor"),
        ("file.font", "font file", "font,ttf,otf,typeface", "app.font-viewer"),
    ];
    for &(id, name, alias, shown_by) in &formats {
        add(id, name, "a kind of file", KIND_SOFTWARE, "file", &split_comma(alias));
        if has(g, shown_by) {
            e(shown_by, id, REL_SHOWS, 0.9, None);
        }
    }
    // That a program exists as a file is a truth of the concept, not something
    // to be looked for on the screen.
    g.add_concept(&Concept {
        id: "file.executable".into(),
        name: "executable".into(),
        description: "a file that is a program, ready to run".into(),
        kind: KIND_SOFTWARE.into(),
        aliases: strs(&["executable", "binary", "program file", "app", "run file"]),
        assumed: 0.95,
        ..Default::default()
    });
    e("file.executable", "file", REL_IS_A, 0.95, None);
    if has(g, "desktop.terminal") {
        e("desktop.terminal", "file.executable", REL_SHOWS, 0.8, None);
    }
    add(
        "app.font-viewer",
        "Font Viewer",
        "a program that shows fonts",
        KIND_SOFTWARE,
        "program",
        &["font viewer", "fonts", "gnome fonts", "kfontview"],
    );

    // ---- Windows and their controls ---------------------------------------------
    world_group(
        g,
        "desktop",
        KIND_DESKTOP,
        &[
        ("ui.title-bar", "title bar", "title bar,window title bar,caption", "the strip at the top of a window naming it", ""),
        ("ui.menu-bar", "menu bar", "menu bar,menubar", "the row of menus under a title bar", ""),
        ("ui.system-menu", "window menu", "window menu,system menu,alt space menu", "the menu of a window's own actions", ""),
        ("ui.resize-handle", "resize handle", "resize handle,corner handle,window edge,window border grip", "the corner or edge a window is resized by", ""),
        ("ui.snapping", "window snapping", "snapping,snap,tiling,tile,aero snap,half screen", "placing a window against a screen edge or half of the screen", ""),
        ("ui.modal", "modal dialog", "modal,modal dialog,blocking dialog", "a dialog that must be answered before anything else", ""),
        ("ui.file-chooser", "file chooser", "file chooser,open dialog,save dialog,file picker", "the dialog that asks for a file", ""),
        ("ui.message-box", "message box", "message box,alert,warning dialog,error dialog,confirmation dialog", "a small dialog with a message and buttons", ""),
        ("ui.wizard", "wizard", "wizard,setup assistant,assistant", "a dialog leading through steps", ""),
        ("ui.popover", "popover", "popover,popup", "a small panel appearing near a control", ""),
        ("ui.spinner", "spinner", "spinner,busy indicator,loading indicator,throbber", "a mark showing work in progress", ""),
        ("ui.breadcrumb", "breadcrumb", "breadcrumb,breadcrumbs,path bar,path crumbs", "the trail of folders leading to the current one", ""),
        ("ui.tree-view", "tree view", "tree view,tree,expander,outline", "a list with expandable branches", ""),
        ("ui.icon-view", "icon view", "icon view,grid view,thumbnails,icon grid", "items shown as icons", ""),
        ("ui.split-view", "split view", "split view,split pane,panes,divider", "two areas divided by a bar", ""),
        ("ui.filter", "filter", "filter,filters,filter box", "what narrows a list to matching items", ""),
        ("ui.sort", "sorting", "sort,sorting,sort order,arrange by", "the order of a list", ""),
        ("ui.focus", "input focus", "focus,input focus,focused,focused window,active window", "the control or window receiving keyboard input", ""),
        ("ui.tab-order", "tab order", "tab order,tab stop,focus order", "the order controls receive focus with Tab", ""),
        ("ui.hover", "hover state", "hover,hovered,mouse over,rollover", "the state of being under the pointer", ""),
        ("ui.disabled", "disabled control", "disabled,greyed out,grayed out,inactive control", "a control that cannot be used now", ""),
        ("ui.placeholder", "placeholder", "placeholder,hint text,example text", "the text shown in an empty field", ""),
        ("ui.badge", "badge", "badge,count badge,notification badge", "a small mark showing a count", ""),
        ("ui.icon-button", "icon button", "icon button,symbolic button", "a button shown only as an icon", ""),
        ("ui.toggle-button", "toggle button", "toggle button,toggle,switch button", "a button that is either on or off", ""),
        ("ui.accelerator", "keyboard shortcut label", "shortcut label,accelerator,key cap,ctrl+s label", "the text on a control naming its shortcut", ""),
        ("ui.text-selection", "text selection", "text selection,selected text,highlighted text,selection highlight", "text marked for the next action", ""),
        ("ui.caret", "text caret", "caret,text cursor,insertion point,blinking cursor", "the mark where typed text goes", ""),
        ("ui.scroll-thumb", "scroll thumb", "scroll thumb,scrollbar thumb,scroll handle", "the part of a scrollbar that is dragged", ""),
        ("ui.toast", "toast", "toast,snackbar,popup message", "a brief message at a screen edge", ""),
        ("ui.infobar", "info bar", "info bar,infobar,banner,inlay banner", "a message band inside a window", ""),
        ("ui.section", "section", "section,group box,fieldset,category", "a titled group of controls", ""),
        ("ui.resize-corner", "window corner", "window corner,corner", "a corner of a window", ""),
        ("ui.side", "window edge", "window edge,window side,window border", "an edge of a window", ""),
        ("ui.stacking", "stacking order", "stacking order,z-order,bring to front,send to back,on top,behind", "which window lies over which", ""),
        ("ui.foreground", "foreground window", "foreground window,front window,top window,active window", "the window in front of the others", ""),
        ],
    );
    for id in [
        "ui.title-bar",
        "ui.menu-bar",
        "ui.resize-handle",
        "ui.system-menu",
    ] {
        e(
            "desktop.window",
            id,
            REL_HAS_PART,
            0.4,
            Some(json!({"optional": true})),
        );
    }
    e("desktop.window", "ui.stacking", REL_HAS_STATE, 0.9, None);
    e("desktop.window", "ui.focus", REL_HAS_STATE, 0.5, None);

    // ---- Time ---------------------------------------------------------------------
    world_group(
        g,
        "time",
        KIND_TIME,
        &[
        ("time.second", "second", "second,seconds,sec", "the base unit of time", ""),
        ("time.minute", "minute", "minute,minutes,min", "sixty seconds", ""),
        ("time.hour", "hour", "hour,hours,hr", "sixty minutes", ""),
        ("time.day", "day", "day,days,daily", "twenty-four hours", ""),
        ("time.week", "week", "week,weeks,weekly", "seven days", ""),
        ("time.month", "month", "month,months,monthly", "about thirty days", ""),
        ("time.year", "year", "year,years,yearly,annual", "twelve months", ""),
        ("time.date", "date", "date,calendar date,day of month", "a named day", ""),
        ("time.clock-time", "time of day", "time of day,time,clock time,hour of day", "the time shown by a clock", ""),
        ("time.timezone", "time zone", "time zone,timezone,utc,local time", "the offset of a place's clock", ""),
        ("time.schedule", "schedule", "schedule,scheduled,timetable,agenda", "what happens when", ""),
        ("time.alarm", "alarm", "alarm,alarm clock,reminder", "something that goes off at a time", ""),
        ("time.timer", "timer", "timer,countdown,stopwatch", "what measures a span", ""),
        ("time.deadline", "deadline", "deadline,due date,due", "the time by which something must be done", ""),
        ("time.recurring", "recurring", "recurring,repeated,periodic,every day,every hour,regular", "happening again and again", ""),
        ("time.elapsed", "elapsed time", "elapsed,elapsed time,time passed,so far", "the time that has passed", ""),
        ("time.remaining", "remaining time", "remaining,time left,eta,estimated time", "the time still to go", ""),
        ("time.timestamp", "timestamp", "timestamp,date stamp,time stamp", "the moment something happened, as a number", ""),
        ("time.instant", "instant", "instant,moment,right now,at once,immediately", "a point in time without duration", ""),
        ("time.interval", "interval", "interval,window of time,time window,time range", "a span between two moments", ""),
        ("time.frequency", "frequency", "frequency,rate,how often,per second,hertz", "how often something happens", ""),
        ("time.past", "past", "past,before,earlier,ago,previously,history", "what already happened", ""),
        ("time.present", "present", "present,now,current,currently,right now,at the moment", "this moment", ""),
        ("time.future", "future", "future,later,after,afterwards,soon,upcoming", "what has not happened yet", ""),
        ("time.pause", "pause", "pause,paused,suspend,wait", "stopping for a time", ""),
        ("time.resume", "resume", "resume,continue,carry on,unpause", "going on after a pause", ""),
        ("time.retry", "retry", "retry,try again,reattempt,again", "doing again after a failure", ""),
        ("time.timeout", "timeout", "timeout,time out,time limit,run out of time", "giving up after a time", ""),
        ],
    );
    for id in [
        "time.second",
        "time.minute",
        "time.hour",
        "time.day",
        "time.week",
        "time.month",
        "time.year",
        "time.interval",
        "time.elapsed",
        "time.remaining",
    ] {
        e(id, "duration", REL_IS_A, 0.95, None);
    }

    // ---- Thinking: goals, plans, costs, risks, trust --------------------------------
    world_group(
        g,
        "concept",
        KIND_ABSTRACT,
        &[
        ("goal", "goal", "goal,aim,objective,target,intention,purpose", "what an action is for", ""),
        ("subgoal", "subgoal", "subgoal,sub-goal,intermediate goal,step goal", "a goal on the way to another", ""),
        ("plan", "plan", "plan,planning,approach,strategy,roadmap", "an ordered set of steps toward a goal", ""),
        ("step", "step", "step,steps,stage,phase,stage of work", "one part of a plan", ""),
        ("sequence", "sequence", "sequence,order,ordering,succession,one after another", "things in order", ""),
        ("prerequisite", "prerequisite", "prerequisite,precondition,requirement,precondition,needed first,depends on", "what must hold before something can", ""),
        ("alternative", "alternative", "alternative,option,other way,choice,variant,fallback,plan b", "another way to the same end", ""),
        ("attempt", "attempt", "attempt,try,trying,effort,iteration", "one try", ""),
        ("hypothesis", "hypothesis", "hypothesis,guess,assumption,supposition,idea,theory", "something taken as true for now", ""),
        ("observation", "observation", "observation,observe,seeing,noticing,what is seen", "something taken in from the world", ""),
        ("evidence", "evidence", "evidence,proof,sign,indication,signal", "what supports a belief", ""),
        ("belief", "belief", "belief,beliefs,what is thought", "something held as true", ""),
        ("confidence", "confidence", "confidence,certainty,sureness,how sure", "how strongly something is held", ""),
        ("uncertainty", "uncertainty", "uncertainty,doubt,unsure,unknown", "not knowing", ""),
        ("result", "result", "result,outcome,what happened,consequence", "what an action led to", ""),
        ("success", "success", "success,successful,worked,achieved,done", "the goal being reached", ""),
        ("failure", "failure", "failure,failed,broke,did not work,error", "the goal not being reached", ""),
        ("cost", "cost", "cost,price,effort,expense,work needed", "what must be spent", ""),
        ("benefit", "benefit", "benefit,gain,value,worth,use", "what is gotten", ""),
        ("risk", "risk", "risk,danger,hazard,peril", "the chance of harm", ""),
        ("safety", "safety", "safety,safe,harmless,secure", "the absence of harm", ""),
        ("criticality", "criticality", "criticality,how critical,criticality level,severity", "how much harm a mistake would do", ""),
        ("consequence", "consequence", "consequence,consequences,effect,impact,implication,ramification", "what follows from an action", ""),
        ("side-effect", "side effect", "side effect,side effects,unintended effect,collateral", "what follows that was not meant", ""),
        ("irreversible", "irreversible", "irreversible,cannot be undone,permanent,undoable,final", "what cannot be taken back", ""),
        ("reversible", "reversible", "reversible,can be undone,undoable,restorable", "what can be taken back", ""),
        ("trust", "trust", "trust,trusted,trustworthy,reliable source,confidence in source", "how much a source may be relied on", ""),
        ("distrust", "distrust", "distrust,distrusted,untrusted,mistrust", "what may not be relied on", ""),
        ("source", "source", "source,origin,where it came from,provenance", "where something came from", ""),
        ("reliability", "reliability", "reliability,dependability,consistency", "how often something holds", ""),
        ("verification", "verification", "verification,verify,confirm,check,validate,make sure", "checking that something is so", ""),
        ("question", "question", "question,query,ask,asking,inquiring", "something to be answered", ""),
        ("answer", "answer", "answer,reply,response,solution", "what settles a question", ""),
        ("knowledge", "knowledge", "knowledge,knowing,facts,what is known", "what is held to be true", ""),
        ("memory", "memory", "memory,remembering,recall,recollection", "keeping what was", ""),
        ("skill", "skill", "skill,skills,know-how,ability,competence,proficiency", "a way of doing something learned", ""),
        ("procedure", "procedure", "procedure,recipe,routine,method,algorithm,workflow,process steps", "a fixed way of doing something", ""),
        ("tool", "tool", "tool,tools,instrument,utility,means", "what an action is done with", ""),
        ("capability", "capability", "capability,abilities,what can be done,power", "what something is able to do", ""),
        ("possibility", "possibility", "possibility,possible,feasible,can be done,achievable", "what could happen", ""),
        ("impossibility", "impossibility", "impossibility,impossible,infeasible,cannot be done,unachievable", "what cannot happen", ""),
        ("necessity", "necessity", "necessity,necessary,needed,must,essential", "what must be", ""),
        ("permission", "permission", "permission,allowed,permitted,may,authorization,consent", "what is allowed", ""),
        ("prohibition", "prohibition", "prohibition,forbidden,not allowed,must not,refused", "what is not allowed", ""),
        ("confirmation", "confirmation", "confirmation,confirm,consent,approval,go ahead,are you sure", "a yes before acting", ""),
        ("context", "context", "context,situation,circumstances,what is going on", "what surrounds something", ""),
        ("scope", "scope", "scope,in this context,within,limited to,only here", "what something applies to", ""),
        ("relevance", "relevance", "relevance,relevant,pertinent,matters", "what bears on the matter", ""),
        ("importance", "importance", "importance,important,matters much,priority weight", "how much something matters", ""),
        ("priority", "priority", "priority,first things first,order of importance,urgent first", "what comes first", ""),
        ("urgency", "urgency", "urgency,urgent,pressing,as soon as possible,right away", "how soon something is needed", ""),
        ("budget", "budget", "budget,allowance,limit of resources,time budget", "what may be spent", ""),
        ("limit", "limit", "limit,limits,bound,maximum allowed,cap", "what may not be exceeded", ""),
        ("patience", "patience", "patience,persistent,persist,keep trying,endurance", "going on despite failure", ""),
        ("exploration", "exploration", "exploration,explore,try things,probing,search", "looking for what works", ""),
        ("surprise", "surprise", "surprise,unexpected,anomaly,odd,strange,unusual", "what was not expected", ""),
        ("baseline", "baseline", "baseline,norm,normal,usual,typical,standard", "what is usual", ""),
        ("deviation", "deviation", "deviation,difference,change from normal,anomaly,drift", "what differs from usual", ""),
        ("pattern", "pattern", "pattern,regularity,habit,tendency,trend", "what repeats", ""),
        ("history", "history", "history,timeline,past events,record,log of events", "what happened, in order", ""),
        ("progress", "progress", "progress,how far,advancement,how much done", "how much of a plan is done", ""),
        ("completion", "completion", "completion,complete,finished,done,ready", "a whole done", ""),
        ("event", "event", "event,occurrence,happening,incident", "something that happens at a moment", ""),
        ("trigger", "trigger", "trigger,cause,spark,set off", "what sets something off", ""),
        ("threshold", "threshold", "threshold,cut-off,tipping point,limit value", "the value at which something changes", ""),
        ("tolerance", "tolerance", "tolerance,margin,slack,leeway,allowance", "how much may differ", ""),
        ("precision", "precision", "precision,exactness,accuracy,exact", "how exact something is", ""),
        ("approximation", "approximation", "approximation,estimate,roughly,around", "close enough, not exact", ""),
        ("measurement", "measurement", "measurement,measure,measuring,reading,metric", "a value taken from the world", ""),
        ("unit", "unit", "unit,units,unit of measure", "what a quantity is counted in", ""),
        ("amount", "amount", "amount,quantity,how much,number of,count", "how much there is", ""),
        ("size", "size", "size,how big,dimensions,extent,magnitude", "how big something is", ""),
        ("proportion", "proportion", "proportion,ratio,share,fraction,percentage,percent", "a part relative to the whole", ""),
        ("scale", "scale", "scale,scaling,zoom level,magnification", "how large something is drawn", ""),
        ("extreme", "extreme", "extreme,maximum,minimum,most,least,biggest,smallest,largest,highest,lowest", "the end of a range", ""),
        ("range", "range", "range,spread,span,from-to,interval of values", "between two values", ""),
        ("average", "average", "average,mean,typical,median,norm", "the usual value", ""),
        ("outlier", "outlier", "outlier,odd one,exception,anomalous value", "a value far from the others", ""),
        ],
    );
    for id in [
        "goal",
        "subgoal",
        "plan",
        "step",
        "prerequisite",
        "alternative",
        "attempt",
        "result",
        "success",
        "failure",
        "procedure",
        "skill",
        "tool",
        "capability",
    ] {
        e(id, "action", REL_IS_A, 0.6, None);
    }
    for id in [
        "cost",
        "benefit",
        "risk",
        "safety",
        "criticality",
        "consequence",
        "side-effect",
        "trust",
        "distrust",
        "reliability",
        "confidence",
        "uncertainty",
        "importance",
        "priority",
        "urgency",
        "possibility",
        "impossibility",
        "necessity",
        "relevance",
        "probability",
    ] {
        if id != "probability" {
            e(id, "probability", REL_IS_A, 0.7, None);
        }
    }
    e("action", "goal", REL_REQUIRES, 0.95, None);
    e("action", "consequence", REL_CAUSES, 0.95, None);
    e("plan", "step", REL_HAS_PART, 1.0, Some(json!({"count": -1})));
    e("step", "sequence", REL_LOCATED, 0.9, None);
    e("goal", "subgoal", REL_HAS_PART, 0.7, Some(json!({"optional": true, "count": -1})));
    e("subgoal", "goal", REL_IS_A, 0.95, None);
    e("alternative", "plan", REL_IS_A, 0.8, None);
    e("attempt", "action", REL_IS_A, 0.9, None);
    e("trust", "source", REL_REQUIRES, 0.9, None);
    e("verification", "evidence", REL_REQUIRES, 0.9, None);
    e("criticality", "consequence", REL_REQUIRES, 0.9, None);
    e("risk", "criticality", REL_REQUIRES, 0.8, None);
    e("risk", "possibility", REL_REQUIRES, 0.8, None);
    // Trust levels: the engine itself and what it learned are trusted most;
    // Trust levels: the engine itself and what it learned are trusted most;
    // what comes from outside is examined before it is followed.
    world_group(
        g,
        "trust",
        KIND_ABSTRACT,
        &[
        ("trust.self", "own judgement", "", "what the engine observed and concluded itself", ""),
        ("trust.learned", "learned skill", "learned skill,saved skill,proven skill", "what worked before in this environment", ""),
        ("trust.user", "the user", "user,operator,the person,human", "who the engine works for", ""),
        ("trust.external", "outside source", "outside source,external source,web site,random web site,stranger", "anything not the engine or its user", ""),
        ("trust.llm", "language model", "language model,llm,ai model,suggested by model", "a model's suggestion: examined, never obeyed blindly", ""),
        ],
    );
    e("trust.self", "trust", REL_IS, 1.0, None);
    e("trust.learned", "trust", REL_IS, 0.95, None);
    e("trust.user", "trust", REL_IS, 0.95, None);
    e("trust.external", "trust", REL_IS, 0.2, None);
    e("trust.llm", "trust", REL_IS, 0.5, None);
    e("trust.external", "distrust", REL_IS, 0.8, None);
    e("confirmation", "trust.user", REL_REQUIRES, 0.9, None);
    // Criticality levels.
    world_group(
        g,
        "criticality",
        KIND_ABSTRACT,
        &[
        ("criticality.low", "harmless", "harmless,low risk,minor,safe to try,reversible", "a mistake costs nothing", ""),
        ("criticality.medium", "moderate", "moderate risk,medium risk,noticeable,annoying", "a mistake costs time", ""),
        ("criticality.high", "serious", "serious,high risk,dangerous,damaging", "a mistake loses work", ""),
        ("criticality.critical", "critical", "critical,destructive,catastrophic,system-destroying,unrecoverable", "a mistake breaks the system", ""),
        ],
    );
    e("criticality.low", "reversible", REL_REQUIRES, 0.9, None);
    e("criticality.critical", "irreversible", REL_REQUIRES, 0.8, None);

    // ---- People and observation -------------------------------------------------------
    world_group(
        g,
        "human",
        KIND_ROOT,
        &[
        ("person", "person", "person,people,human,human being,man,woman,child,somebody", "a human being", ""),
        ("observer", "observer", "observer,onlooker,viewer,spectator,witness,watcher", "one who looks at something", ""),
        ("operator", "operator", "operator,user,end user,owner,admin,administrator,account holder", "the person at the computer", ""),
        ("eye", "eye", "eye,eyes,sight,vision", "what a person sees with", ""),
        ("attention", "attention", "attention,attention region,looking at,focus of attention,watching", "where a person's looking is directed", ""),
        ("field-of-view", "field of view", "field of view,what can be seen,sight,peripheral", "what a person can see at once", ""),
        ("visible", "visible", "visible,seeable,in view,can be seen,shown", "able to be seen", ""),
        ("invisible", "not visible", "invisible,not visible,cannot be seen,unseen,hidden from view", "not able to be seen", ""),
        ("covered", "covered", "covered,occluded,blocked,obscured,hidden behind,behind something", "something lies over it", ""),
        ("occlusion", "covering", "covering,occlusion,overlap,overlapping,lying over,on top of", "something lying over something else", ""),
        ("transparency", "transparency", "transparency,transparent,translucent,opaque,see-through", "whether things show through", ""),
        ("distraction", "distraction", "distraction,clutter,mess,busy screen,too much on screen", "what pulls attention away", ""),
        ("screen-region", "screen region", "screen region,region,area of the screen,part of the screen,part of screen,zone", "a part of the screen", ""),
        ("whole-screen", "whole screen", "whole screen,entire screen,full screen,all of the screen,everything on screen", "all of the screen", ""),
        ("readability", "readability", "readability,legible,readable,clear,too small to read", "whether text can be read", ""),
        ("contrast", "contrast", "contrast,brightness difference,washed out,too dark,too bright", "how different light and dark are", ""),
        ("brightness", "brightness", "brightness,luminance,screen brightness,backlight", "how light the screen is", ""),
        ("volume", "volume", "volume,loudness,sound level,mute,unmute", "how loud the sound is", ""),
        ],
    );
    for id in ["visible", "invisible", "covered", "transparency"] {
        e(id, "state", REL_IS_A, 0.9, None);
    }
    e("operator", "person", REL_IS_A, 0.95, None);
    e("observer", "person", REL_IS_A, 0.95, None);
    e("user", "operator", REL_IS_A, 0.9, None);
    e("observer", "eye", REL_HAS_PART, 0.9, None);
    e("person", "eye", REL_HAS_PART, 0.95, None);
    e("observer", "display", REL_REQUIRES, 0.9, None);
    e("eye", "visible", REL_REQUIRES, 0.6, None);
    e("visible", "display", REL_REQUIRES, 0.9, None);
    e("visible", "covered", REL_EXCLUDES, 0.95, None);
    e("occlusion", "covered", REL_CAUSES, 0.95, None);
    e("occlusion", "invisible", REL_CAUSES, 0.9, None);
    e("desktop.window", "background", REL_COVERS, 0.9, Some(json!({"note": "a window lies over the desktop"})));
    for id in [
        "desktop.window",
        "desktop.menu",
        "desktop.panel",
        "desktop.dialog",
        "desktop.launcher",
        "desktop.icon",
    ] {
        e(
            id,
            "occlusion",
            REL_CAUSES,
            0.7,
            Some(json!({"optional": true, "note": "what it lies over cannot be seen"})),
        );
        e(id, "display", REL_REQUIRES, 0.95, None);
    }
    e("display", "screen-region", REL_HAS_PART, 1.0, Some(json!({"count": -1})));
    e("display", "whole-screen", REL_IS_A, 0.9, None);
    e("display", "observer", REL_SHOWS, 0.9, Some(json!({"note": "the screen is what a person looks at"})));
    e("human", "visible", REL_EXPECTS, 0.0, None);
    // Why an observer cannot see something: it is not there, or it is covered.
    e("not-exist", "invisible", REL_CAUSES, 0.95, None);

    // ---- Existence and realism ---------------------------------------------------------

    // ---- Existence and realism ---------------------------------------------------------
    world_group(
        g,
        "exist",
        KIND_ROOT,
        &[
        ("real", "real", "real,actual,existing now,genuine", "what exists in the world", ""),
        ("fictional", "fictional", "fictional,imaginary,made up,mythical,legendary,fantasy", "what exists only in stories", ""),
        ("extinct", "extinct", "extinct,died out,extinct species,no longer alive", "a kind of living thing that no longer exists", ""),
        ("alive", "alive", "alive,living,living thing,organism", "what lives", ""),
        ("dead", "dead", "dead,died,no longer alive,deceased", "what stopped living", ""),
        ("dinosaur", "dinosaur", "dinosaur,dinosaurs,t-rex,velociraptor", "an extinct kind of reptile", ""),
        ("animal", "animal", "animal,animals,creature,beast", "a living thing that moves and eats", ""),
        ("plant", "plant", "plant,plants,flora,tree,flower", "a living thing that grows in place", ""),
        ("species", "species", "species,kind of living thing,breed", "a kind of living thing", ""),
        ("fossil", "fossil", "fossil,fossils,bones,remains", "what is left of a dead living thing", ""),
        ("de-extinction", "de-extinction", "de-extinction,bring back,revive,clone,resurrect,recreate", "making an extinct kind live again", ""),
        ("time.prehistoric", "prehistoric", "prehistoric,ancient,before history,millions of years ago", "the time before writing", ""),
        ],
    );
    e("dinosaur", "animal", REL_IS_A, 0.95, None);
    e("dinosaur", "extinct", REL_IS, 0.99, None);
    e("dinosaur", "exist", REL_EXCLUDES, 0.99, Some(json!({"note": "no dinosaur exists now"})));
    e("animal", "alive", REL_IS, 0.9, None);
    e("plant", "alive", REL_IS, 0.9, None);
    e("extinct", "dead", REL_IS, 0.95, None);
    e("extinct", "exist", REL_EXCLUDES, 0.98, None);
    e("fictional", "real", REL_EXCLUDES, 0.95, None);
    e("fictional", "exist", REL_EXCLUDES, 0.9, None);
    e("de-extinction", "dinosaur", REL_CAUSES, 0.3, Some(json!({"note": "not possible today"})));
    e("de-extinction", "possibility", REL_IS, 0.02, None);

    // ---- More actions --------------------------------------------------------------
    let actions = [
        ("act.install", "install", "install,installation,set up,setup,add program", "make a program exist on this computer by installing its package", ""),
        ("act.uninstall", "uninstall", "uninstall,remove program,remove package", "remove a program's package from this computer", "medium"),
        ("act.update", "update", "update,refresh packages,update package list", "bring the list of packages up to date", ""),
        ("act.upgrade", "upgrade", "upgrade,update system,update all packages,upgrade packages,system update", "install the newer versions of packages", "medium"),
        ("act.search", "search", "search,look for,find,find out,google,lookup,look up", "look for information or a thing", ""),
        ("act.create", "create", "create,make,new,new file,new folder,mkfile,mkdir,touch,add", "bring something into existence", ""),
        ("act.compress", "compress", "compress,archive,zip,pack,bundle up", "put files into an archive", ""),
        ("act.extract", "extract", "extract,unzip,unpack,unarchive,decompress", "take files out of an archive", ""),
        ("act.mount", "mount", "mount,attach,connect disk", "make a file system available", ""),
        ("act.unmount", "unmount", "unmount,detach,eject,safely remove", "make a file system unavailable", ""),
        ("act.sudo", "run as root", "run as root,sudo,as administrator,with root rights,elevated", "run a command with administrator rights", "high"),
        ("act.kill-process", "end process", "end process,kill process,kill,stop process,terminate,force quit,force quit", "stop a running program", "medium"),
        ("act.restart-service", "restart service", "restart service,restart daemon,service restart", "restart a system service", "medium"),
        ("act.stop-service", "stop service", "stop service,stop daemon", "stop a system service", "high"),
        ("act.start-service", "start service", "start service,start daemon", "start a system service", ""),
        ("act.reveal", "reveal", "reveal,show again,make visible,uncover,uncover it,bring back,see again", "make something visible by removing what covers it", ""),
        ("act.cover", "cover", "cover,hide behind,put over", "put something over something else", ""),
        ("act.tile", "tile", "tile,snap,place side by side,half left,half right,split screen", "place windows beside each other", ""),
        ("act.resize", "resize", "resize,make bigger,make smaller,change size,enlarge,shrink", "change the size of a window", ""),
        ("act.rotate", "rotate", "rotate,turn,flip", "turn an image or a screen", ""),
        ("act.switch-workspace", "switch workspace", "switch workspace,change workspace,next workspace,previous workspace,go to workspace,select workspace,another workspace,select another workspace,switch to another workspace,switch desktop,change desktop,next desktop,previous desktop,switch to the next workspace,go to the next workspace,change virtual desktop,next virtual desktop,switch virtual desktop,select a different workspace", "go to another virtual desktop", ""),
        ("act.move-to-workspace", "move to workspace", "move to workspace,send to workspace,move window to desktop", "move a window to another virtual desktop", ""),
        ("act.set-volume", "set volume", "set volume,change volume,turn up,turn down,volume up,volume down,mute,unmute", "set how loud the sound is", ""),
        ("act.set-brightness", "set brightness", "set brightness,change brightness,brightness up,brightness down", "set how light the screen is", ""),
        ("act.connect-wifi", "connect to Wi-Fi", "connect to wi-fi,connect wifi,connect to network,join network,connect to internet", "join a wireless network", "medium"),
        ("act.disconnect", "disconnect", "disconnect,disconnect network,turn off wifi,turn off wi-fi,go offline", "leave a network", "medium"),
        ("act.pair-bluetooth", "pair Bluetooth device", "pair bluetooth,pair device,pair headphones,pair mouse,connect bluetooth", "pair a Bluetooth device", ""),
        ("act.sleep", "sleep", "sleep,suspend,stand by,put to sleep", "put the computer to sleep", "high"),
        ("act.hibernate", "hibernate", "hibernate", "save the session to disk and power off", "high"),
        ("act.record-screen", "record screen", "record screen,screen record,start recording,screencast", "record what happens on the screen", ""),
        ("act.replace", "replace", "replace,substitute,swap", "put something else in place of something", ""),
        ("act.save-as", "save as", "save as,save with name,export", "save under a new name", ""),
        ("act.export", "export", "export,convert to", "write content in another format", ""),
        ("act.import", "import", "import,bring in", "bring content in from another file", ""),
        ("act.print", "print", "print,print out", "print a document", ""),
        ("act.preview", "preview", "preview,show preview", "show how something will look", ""),
        ("act.reset", "reset", "reset,restore defaults,restore defaults,clear settings", "bring back the defaults", "medium"),
        ("act.clear", "clear", "clear,empty,erase,remove all,delete all", "take everything out", "medium"),
        ("act.filter", "filter", "filter,show only,narrow down,hide others", "show only what matches", ""),
        ("act.expand", "expand", "expand,open up,show more,unfold,show details", "show more", ""),
        ("act.collapse", "collapse", "collapse,fold,hide details,close up", "show less", ""),
        ("act.pin", "pin", "pin,keep on top,always on top,stick", "keep something in place or on top", ""),
        ("act.unpin", "unpin", "unpin,unstick,not always on top", "let something move", ""),
        ("act.enable", "enable", "enable,turn on,activate,switch on", "make something active", ""),
        ("act.disable", "disable", "disable,turn off,deactivate,switch off", "make something inactive", "medium"),
        ("act.toggle", "toggle", "toggle,switch,flip", "switch between two states", ""),
        ("act.confirm", "confirm", "confirm,accept,agree,ok,yes,proceed,apply", "answer yes to a dialog", ""),
        ("act.next", "next", "next,continue,forward in dialog,skip", "go to the next step", ""),
        ("act.close-others", "close others", "close others,close other windows,close everything else", "close every window but one", ""),
        ("act.close-all", "close everything", "close everything,close all windows,close every window,close everything else,close all apps,shut everything", "close every window and menu", ""),
        ("act.minimize-all", "minimize all", "minimize all,hide all windows,show desktop", "hide every window", ""),
        ("act.restore", "restore", "restore,unmaximize,bring back,unshade", "bring a window back from maximized or minimized", ""),
        ("act.format-disk", "format disk", "format disk,format,format drive,erase disk,wipe disk,wipe drive", "erase everything on a disk", "critical"),
        ("act.delete-system-files", "delete system files", "delete system files,remove system files,rm rf root,delete everything on disk,wipe the system,erase the system", "delete the operating system's own files", "critical"),
        ("act.shutdown", "shut down", "shut down,shutdown,power off,poweroff,turn off computer,turn off the computer", "end the session and power off", "critical"),
        ("act.restart", "restart", "restart,reboot,restart computer,restart the computer", "end the session and start again", "high"),
        ("act.logout", "log out", "log out,logout,sign out", "end the session", "high"),
    ];
    for &(id, name, alias, desc, critical) in &actions {
        let mut al: Vec<String> = Vec::new();
        for x in split_comma(alias) {
            let x = x.trim();
            if !x.is_empty() {
                al.push(x.to_string());
            }
        }
        if has(g, id) {
            with_concept(g, id, |c| {
                c.aliases.extend(al.iter().cloned());
                c.taskable = true;
            });
        } else {
            let mut c = Concept {
                id: id.into(),
                name: name.into(),
                description: desc.into(),
                kind: KIND_ACTION.into(),
                aliases: al.clone(),
                ..Default::default()
            };
            if !critical.is_empty() {
                c.attributes.insert("criticality".into(), json!(critical));
            }
            g.add_concept(&c);
            e(id, "action", REL_IS_A, 1.0, None);
            continue;
        }
        if !critical.is_empty() {
            with_concept(g, id, |c| {
                c.attributes.insert("criticality".into(), json!(critical));
            });
        }
    }
    e("act.close-all", "action", REL_IS_A, 1.0, None);
    // Creating: a folder is made with the file manager's own "new folder"
    // (its button, or Ctrl+Shift+N then the name), or with a command.
    e("folder", "act.create", REL_AFFORDS, 0.95, None);
    e("file", "act.create", REL_AFFORDS, 0.8, None);
    e("act.create", "act.click", REL_MEANS, 0.8, Some(json!({"scope": "folder", "target": "fm.new-folder-button", "requires": "desktop.file-manager", "thenType": "name", "note": "the file manager's New Folder button, then the name"})));
    e("act.create", "act.type", REL_MEANS, 0.75, Some(json!({"scope": "folder", "key": "ctrl+shift+n", "enter": true, "requires": "desktop.file-manager", "note": "Ctrl+Shift+N makes a folder in the file manager, then the name is typed"})));
    e("act.create", "act.run", REL_MEANS, 0.7, Some(json!({"scope": "folder", "host": true, "command": true, "verify": "exit", "cmd": "mkdir -p -- {name}", "note": "a folder is made with mkdir"})));
    cmd("folder", "mkdir -p -- {name}", 0.9, "");
    e("act.create", "act.run", REL_MEANS, 0.7, Some(json!({"scope": "file", "host": true, "command": true, "verify": "exit", "cmd": "touch -- {name}", "note": "an empty file is made with touch"})));
    cmd("file", "touch -- {name}", 0.8, "");
    e("folder", "desktop.window", REL_EXPECT, 0.0, None);

    e("desktop", "act.close-all", REL_AFFORDS, 0.9, None);
    e("program", "act.close-all", REL_AFFORDS, 0.7, None);
    e("act.close-all", "desktop.window", REL_EXPECT, 0.9, Some(json!({"after": ["act.close-all"], "gone": true, "minMs": 100, "maxMs": 6000})));
    // A dialog is closed by its Cancel button; the session's own logout
    // dialog too — the engine never logs out, restarts or shuts down by way
    // of a key that reached the desktop.
    e("act.close", "act.click", REL_MEANS, 0.85, Some(json!({"scope": "desktop.dialog", "target": "desktop.entry.cancel", "note": "dialogs are closed by their Cancel button"})));
    e("desktop.entry.cancel", "act.close", REL_CAUSES, 0.9, None);
    e("act.close-others", "desktop.window", REL_EXPECT, 0.8, Some(json!({"after": ["act.close-others"], "gone": true, "minMs": 100, "maxMs": 4000})));
    e("act.minimize-all", "desktop.window", REL_EXPECT, 0.8, Some(json!({"after": ["act.minimize-all"], "gone": true, "minMs": 100, "maxMs": 3000})));
    e("act.minimize-all", "act.show-desktop", REL_IS, 0.9, None);
    e("act.restore", "act.maximize", REL_EXCLUDES, 0.9, None);
    e("background", "act.reveal", REL_AFFORDS, 0.9, None);
    e("display", "act.reveal", REL_AFFORDS, 0.7, None);
    e("act.reveal", "act.close-all", REL_MEANS, 0.7, Some(json!({"scope": "background", "note": "what covers it is closed"})));
    e("act.reveal", "visible", REL_CAUSES, 0.9, None);
    e("visible", "background", REL_EXPECT, 0.8, Some(json!({"after": ["act.reveal"], "minMs": 200, "maxMs": 4000})));
    // Programs come to a computer as packages, or as files downloaded.
    e("program", "file.executable", REL_REQUIRES, 0.95, Some(json!({"note": "to run, a program must exist as a file on this computer"})));
    e("file.executable", "file-system", REL_REQUIRES, 0.98, None);
    e("package", "file.package", REL_IS_A, 0.9, None);
    e("act.install", "program", REL_CAUSES, 0.9, Some(json!({"note": "installing makes the program exist here"})));
    e("act.install", "package-manager", REL_REQUIRES, 0.95, None);
    e("act.install", "package-repository", REL_REQUIRES, 0.8, None);
    e("act.uninstall", "program", REL_EXCLUDES, 0.9, None);
    e("act.upgrade", "act.update", REL_REQUIRES, 0.8, None);
    // Package management: update and upgrade work through whichever package
    // manager is installed on the computer.
    for cid in [
        "term.package",
        "term.package-manager",
        "operating-system",
        "computer",
        "display",
    ] {
        e(cid, "act.update", REL_AFFORDS, 0.9, None);
        e(cid, "act.upgrade", REL_AFFORDS, 0.9, None);
    }
    e("act.update", "act.run", REL_MEANS, 0.9, Some(json!({"host": true, "command": true, "verify": "exit", "note": "refresh the system package index"})));
    e("act.upgrade", "act.run", REL_MEANS, 0.9, Some(json!({"host": true, "command": true, "verify": "exit", "note": "update and upgrade installed packages"})));
    for cid in ["act.update", "term.package", "term.package-manager"] {
        e(cid, "command", REL_DONE_BY, 0.9, Some(json!({"cmd": "apt-get update", "action": "act.update"})));
        e(cid, "command", REL_DONE_BY, 0.75, Some(json!({"cmd": "dnf check-update || true", "action": "act.update"})));
        e(cid, "command", REL_DONE_BY, 0.75, Some(json!({"cmd": "pacman -Sy --noconfirm", "action": "act.update"})));
        e(cid, "command", REL_DONE_BY, 0.75, Some(json!({"cmd": "zypper refresh", "action": "act.update"})));
    }
    for cid in ["act.upgrade", "term.package", "term.package-manager"] {
        e(cid, "command", REL_DONE_BY, 0.9, Some(json!({"cmd": "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y", "action": "act.upgrade"})));
        e(cid, "command", REL_DONE_BY, 0.75, Some(json!({"cmd": "dnf upgrade -y", "action": "act.upgrade"})));
        e(cid, "command", REL_DONE_BY, 0.75, Some(json!({"cmd": "pacman -Syu --noconfirm", "action": "act.upgrade"})));
        e(cid, "command", REL_DONE_BY, 0.75, Some(json!({"cmd": "zypper update -y", "action": "act.upgrade"})));
    }
    // Panel clock is a panel item that shows the current time and opens a calendar/time popup on click.
    add("de.panel-clock", "clock", "the time shown on a panel", KIND_DESKTOP, "desktop.panel-item", &["clock", "panel clock", "time applet", "time", "current time", "the time", "digital clock", "clock widget"]);
    with_concept(g, "de.panel-clock", |c| {
        c.probers.push("pixel.synth".into());
        c.probers.push("pixel.panel-clock".into());
        c.prior = 0.65;
        c.false_positive = 0.08;
        c.taskable = true;
    });
    e("de.panel-clock", "time", REL_SHOWS, 0.95, None);
    e("de.panel-clock", "rel.inside", REL_LOCATED, 0.95, Some(json!({"of": "desktop.panel"})));
    e("de.panel-clock", "act.open", REL_AFFORDS, 0.9, None);
    e("de.panel-clock", "act.click", REL_AFFORDS, 0.95, None);
    e("de.panel-clock", "desktop.popup", REL_EXPECT, 0.8, Some(json!({"after": ["act.click", "act.open"], "minMs": 100, "maxMs": 2000})));
    e("net.download", "net.connection", REL_REQUIRES, 0.98, None);
    e("net.download", "file", REL_CAUSES, 0.95, Some(json!({"note": "downloading makes a file exist here"})));
    e("net.download", "act.search", REL_REQUIRES, 0.5, Some(json!({"optional": true, "note": "one must first find where"})));
    e("act.search", "net.connection", REL_REQUIRES, 0.8, None);
    e("act.search", "desktop.web-browser", REL_MEANS, 0.0, None); // the generic way, named for traversal
    // A program that is not on this computer may be installed with whatever
    // package manager the distribution has (checked when the way is used).
    cmd("program", "{installer} install -y {name}", 0.12, "");
    e("act.open", "act.run", REL_MEANS, 0.12, Some(json!({"scope": "program", "host": true, "command": true, "install": true, "note": "install it with the package manager this distribution has, then it exists"})));
    cmd("net.download", "{downloader} -L -o {file} {url}", 0.5, "");
    // The wallpaper is the background's picture: the same commands set it.
    for be in g.edges() {
        if be.relation == REL_DONE_BY && be.from == "background" {
            let meta = Value::Object(be.meta.clone().into_iter().collect());
            add_edge(
                g,
                "desktop.wallpaper",
                "command",
                REL_DONE_BY,
                be.p * 0.9,
                Some(meta),
            );
        }
    }
    e("act.set", "act.run", REL_MEANS, 0.7, Some(json!({"scope": "desktop.wallpaper", "host": true, "command": true, "note": "set it with the desktop's own settings command"})));
    // Tools for downloading, as knowledge: each is a way, checked for being there.
    // Tools for downloading, as knowledge: each is a way, checked for being there.
    let tools = [
        ("tool.curl", "curl", "curl", "curl"),
        ("tool.wget", "wget", "wget", "wget"),
        ("tool.aria2c", "aria2c", "aria2c,aria2", "aria2c"),
        ("tool.apt", "apt", "apt,apt-get,advanced package tool", "apt-get"),
        ("tool.dnf", "dnf", "dnf,yum", "dnf"),
        ("tool.pacman", "pacman", "pacman", "pacman"),
        ("tool.zypper", "zypper", "zypper", "zypper"),
        ("tool.snap", "snap", "snap,snapd", "snap"),
        ("tool.flatpak", "flatpak", "flatpak,flathub", "flatpak"),
        ("tool.pip", "pip", "pip,pip3,python package manager", "pip3"),
        ("tool.git", "git", "git,git clone", "git"),
    ];
    for &(id, name, alias, _tool_cmd) in &tools {
        add(
            id,
            name,
            "a command-line tool",
            KIND_SOFTWARE,
            "tool",
            &split_comma(alias),
        );
        e(id, "command", REL_IS_A, 0.9, None);
        e(id, "program", REL_IS_A, 0.9, None);
        e(id, "file-system", REL_REQUIRES, 0.95, None);
    }
    e("net.download", "tool.curl", REL_MEANS, 0.8, None);
    e("net.download", "tool.wget", REL_MEANS, 0.75, None);
    e("net.download", "tool.aria2c", REL_MEANS, 0.4, None);
    e("net.download", "desktop.web-browser", REL_MEANS, 0.6, Some(json!({"note": "the generic way: open a page and follow its link"})));
    e("act.install", "tool.apt", REL_MEANS, 0.8, Some(json!({"requires": "distro.debian"})));
    e("act.install", "tool.dnf", REL_MEANS, 0.7, Some(json!({"requires": "distro.fedora"})));
    e("act.install", "tool.pacman", REL_MEANS, 0.7, Some(json!({"requires": "distro.arch"})));
    e("act.install", "tool.zypper", REL_MEANS, 0.7, Some(json!({"requires": "distro.opensuse"})));
    e("act.install", "tool.snap", REL_MEANS, 0.5, None);
    e("act.install", "tool.flatpak", REL_MEANS, 0.5, None);
    world_group(
        g,
        "linux",
        KIND_ENV,
        &[
        ("distro.debian", "Debian", "debian,debian family", "the Debian family of distributions", ""),
        ("distro.ubuntu", "Ubuntu", "ubuntu,linux mint,mint,pop os,pop!,elementary os", "Ubuntu and its derivatives", ""),
        ("distro.fedora", "Fedora", "fedora,red hat,rhel,centos,rocky,almalinux", "the Fedora/Red Hat family", ""),
        ("distro.arch", "Arch Linux", "arch,arch linux,manjaro,endeavouros", "the Arch family", ""),
        ("distro.opensuse", "openSUSE", "opensuse,suse", "openSUSE", ""),
        ("distro", "distribution", "distribution,distro,linux distribution,flavor", "a particular Linux system", ""),
        ],
    );
    for id in [
        "distro.debian",
        "distro.fedora",
        "distro.arch",
        "distro.opensuse",
    ] {
        e(id, "distro", REL_IS_A, 0.95, None);
        e(id, "linux", REL_IS_A, 0.95, None);
    }
    // Ubuntu is a Debian-family distribution.
    e("distro.ubuntu", "distro.debian", REL_IS_A, 0.95, None);
}
