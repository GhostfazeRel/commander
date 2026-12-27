#!/bin/sh
# Installs commander-server on a Linux machine, so that Commander on your own PC can control Arma servers there.
# It starts with the machine and never runs as root, but as its own user, "commander". Run this again to update it.
# To use an Arma server that another user already has, name that user: ... | sh -s -- NAME
set -e
main() { # so that a download that stops halfway runs nothing
[ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || { echo "This needs 64-bit Linux on an Intel or AMD processor, like the Arma server itself."; exit 1; }
command -v curl >/dev/null || { echo "Please install curl first."; exit 1; }
command -v systemctl >/dev/null || { echo "This needs a system with systemd, like Debian, Ubuntu, Fedora or Arch."; exit 1; }
if [ "$(id -u)" = 0 ]; then
    root=""
elif command -v sudo >/dev/null; then
    root=sudo
else
    echo "Please run this as root, or install sudo first."; exit 1
fi
user="${1:-commander}"
case "$user" in
    root) echo "commander-server doesn't run as root. Name another user: sh -s -- NAME"; exit 1 ;;
    -* | *[!A-Za-z0-9._-]*) echo "That is not a user name: $user"; exit 1 ;;
esac

# Everything that needs root is in here. "sudo sh -c" works the same with and without a password.
new="$(mktemp)"
trap 'rm -f "$new"' EXIT
echo "Downloading commander-server..."
if [ -n "$COMMANDER_SERVER_FILE" ]; then
    cp "$COMMANDER_SERVER_FILE" "$new" # for tests
else
    curl -fL --proto '=https' -o "$new" https://github.com/GhostfazeRel/commander/releases/latest/download/commander-server-linux-x86_64
fi
chmod 755 "$new"
"$new" --version >/dev/null || { echo "The download doesn't run on this system. It needs Ubuntu 22.04, Debian 12 or newer."; exit 1; }

$root sh -es -- "$user" "$new" <<'ROOT'
user="$1"
if ! id "$user" >/dev/null 2>&1; then
    useradd --create-home --shell /bin/sh "$user"
    echo "Made the user $user for it."
fi
home="$(getent passwd "$user" | cut -d: -f6)"
group="$(id -gn "$user")"
[ -d "$home" ] || { echo "The user $user has no home folder."; exit 1; }
# In its own folder that the user may write to, because commander-server updates itself. Made as that user, so a link in
# their home folder can't make root write somewhere else.
dir="$home/.local/share/commander-server"
as() { runuser -u "$user" -- "$@"; }
as mkdir -p "$dir"
as sh -c 'cat > "$1.new" && chmod 755 "$1.new" && mv -f "$1.new" "$1"' sh "$dir/commander-server" < "$2"

# A short command for people, which works for root and for others with sudo.
# setsid: the program belongs to that user, so it must not get root's terminal.
cat > /usr/local/bin/commander-server <<C
#!/bin/sh
[ "\$(id -un)" = "$user" ] && exec env -u XDG_CONFIG_HOME "$dir/commander-server" "\$@"
[ "\$(id -u)" = 0 ] && exec runuser -u "$user" -- setsid -w env -u XDG_CONFIG_HOME HOME="$home" "$dir/commander-server" "\$@"
exec sudo -u "$user" -H setsid -w env -u XDG_CONFIG_HOME "$dir/commander-server" "\$@"
C
chmod 755 /usr/local/bin/commander-server

# KillMode and OOMPolicy: ending, updating or crashing commander-server must not take the Arma servers with it.
cat > /etc/systemd/system/commander-server.service <<S
[Unit]
Description=commander-server for Arma Reforger
After=network-online.target
Wants=network-online.target

[Service]
User=$user
Group=$group
Environment=HOME="$home"
WorkingDirectory=$home
ExecStart="$dir/commander-server"
Restart=always
RestartSec=5
KillMode=process
OOMPolicy=continue
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
S
systemctl daemon-reload
systemctl enable --quiet commander-server
systemctl restart commander-server

# Steam's server tool is a 32-bit program.
if command -v apt-get >/dev/null && ! dpkg -s lib32gcc-s1 >/dev/null 2>&1; then
    echo "Installing lib32gcc-s1, which Steam's server tool needs..."
    { apt-get update -qq </dev/null && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq lib32gcc-s1 </dev/null >/dev/null; } || echo "That didn't work. Installing Arma servers needs it: apt-get install lib32gcc-s1"
fi
if command -v ufw >/dev/null && ufw status 2>/dev/null | grep -q '^Status: active'; then
    ufw allow 8792/tcp comment commander-server >/dev/null
    echo "Opened TCP port 8792 in this machine's firewall (ufw) for Commander. Players need the Arma server's port too: ufw allow 2001/udp"
elif command -v firewall-cmd >/dev/null && firewall-cmd --state >/dev/null 2>&1; then
    firewall-cmd --quiet --permanent --add-port=8792/tcp && firewall-cmd --quiet --reload
    echo "Opened TCP port 8792 in this machine's firewall for Commander. Players need the Arma server's port too: firewall-cmd --permanent --add-port=2001/udp"
fi
ROOT

sleep 2
systemctl is-active --quiet commander-server || { echo "commander-server didn't start. See why: journalctl -u commander-server"; exit 1; }
echo "commander-server is installed and starts with this machine."
/usr/local/bin/commander-server code
echo
echo "For a new code later, run: commander-server code"
}
main "$@"
