#!/bin/sh
# Prepares a throwaway OpenSSH server for the tests in this folder. Run it as root inside a new
# Ubuntu container with openssh-server installed, never on a real machine: it creates users.
#
#   server.sh PUBLISHED_PORT POSTGRES_ADDRESS
#
# Then copy /srv/dbcraft-ssh out, point DBCRAFT_TEST_SSH_DIR at the copy and set
# DBCRAFT_TEST_SSH_PORT to the published port. On Windows, the port forwarding of podman hangs with
# large transfers both ways, also with the official client: run that test inside the container.
set -eu
published=$1
postgres=$2
out=/srv/dbcraft-ssh
rm -rf "$out"
mkdir -p "$out" /run/sshd

rm -f /etc/ssh/ssh_host_*
ssh-keygen -q -A

ssh-keygen -q -t ed25519 -N '' -C '' -f "$out/id_ed25519"
ssh-keygen -q -t ed25519 -N 'frase-secreta' -C '' -f "$out/id_encrypted"
ssh-keygen -q -t rsa -b 3072 -N '' -C '' -f "$out/id_rsa"
for bits in 256 384 521; do
    ssh-keygen -q -t ecdsa -b "$bits" -N '' -C '' -f "$out/id_ecdsa_$bits"
done
ssh-keygen -q -t ed25519 -N '' -C '' -f "$out/id_unauthorized"

# ana: anything. bea: only questions. carla: key and password. dani: no forwarding.
for user in ana bea carla dani; do
    id "$user" >/dev/null 2>&1 || useradd -m "$user"
    echo "$user:clave-secreta" | chpasswd
    install -d -m 700 -o "$user" -g "$user" "/home/$user/.ssh"
    cat "$out"/id_ed25519.pub "$out"/id_encrypted.pub "$out"/id_rsa.pub "$out"/id_ecdsa_*.pub \
        >"/home/$user/.ssh/authorized_keys"
    chown "$user:$user" "/home/$user/.ssh/authorized_keys"
done

# Also on the published port, so that the same known_hosts works from inside the container.
cat >/etc/ssh/sshd_config <<CONFIG
Port 22
Port $published
UsePAM yes
PasswordAuthentication yes
KbdInteractiveAuthentication yes
MaxStartups 100
Match User bea
    AuthenticationMethods keyboard-interactive
Match User carla
    AuthenticationMethods publickey,password
Match User dani
    AllowTcpForwarding no
CONFIG

grep -q pg.interna.test /etc/hosts || echo "$postgres pg.interna.test" >>/etc/hosts

pkill -x sshd 2>/dev/null || true
/usr/sbin/sshd -E /var/log/sshd.log

# Returns whatever it receives, to move large amounts of data both ways.
pkill -f echo-on-7007 2>/dev/null || true
setsid perl -MIO::Socket::INET -e '
    # echo-on-7007
    $SIG{CHLD} = "IGNORE";
    my $server = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => 7007, Listen => 9,
                                       ReuseAddr => 1) or die;
    while (my $client = $server->accept) {
        next if fork;
        my $data;
        while (my $read = sysread $client, $data, 65536) {
            my $sent = 0;
            while ($sent < $read) { $sent += syswrite $client, $data, $read - $sent, $sent or exit; }
        }
        exit;
    }' >/dev/null 2>&1 </dev/null &

for _ in 1 2 3 4 5 6 7 8 9 10; do
    ssh-keyscan 127.0.0.1 >"$out/scan" 2>/dev/null && [ -s "$out/scan" ] && break
    sleep 0.3
done
sed "s/^127\.0\.0\.1 /[127.0.0.1]:$published /" "$out/scan" >"$out/known_hosts"
ssh-keygen -q -H -f "$out/known_hosts"
rm -f "$out/known_hosts.old" "$out/scan"
ssh-keygen -l -f /etc/ssh/ssh_host_ed25519_key.pub | cut -d ' ' -f 2 >"$out/fingerprint"
ssh -V
