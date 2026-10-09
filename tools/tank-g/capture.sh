#!/usr/bin/env bash
# Records the Tank-G's USB traffic on the host while the Windows VM drives it.
#
#   sudo ./capture.sh start        before starting the VM
#   ./capture.sh mark "text"       before each action in the editor (works over ssh)
#   sudo ./capture.sh stop         when done
#
# The capture runs as a system unit, so it survives the desktop session ending
# when the GPU goes to the VM. Marks are timestamped lines that line up with the
# capture timestamps, which is how each burst of frames gets its name.
set -euo pipefail

dir=/var/tmp/tank-g
unit=tankg-capture
vendor_product=4c4a:c755

case "${1:-}" in
  start)
    [[ $EUID -eq 0 ]] || { echo "run start with sudo" >&2; exit 1; }
    bus=$(lsusb -d "$vendor_product" | awk '{print $2 + 0}')
    [[ -n "$bus" ]] || { echo "pedal $vendor_product not found; plug it in first" >&2; exit 1; }
    mkdir -p "$dir"
    chmod 1777 "$dir"
    modprobe usbmon
    stamp=$(date +%Y%m%d-%H%M%S)
    # raw usbmon binary stream (48-byte header + captured data per event); tcpdump runs
    # confined under SELinux and may not write here, a plain cat may.
    systemd-run --unit="$unit" --collect \
      sh -c "exec cat /dev/usbmon$bus > $dir/capture-$stamp.usbmon"
    sleep 1
    systemctl is-active --quiet "$unit" || { journalctl -u "$unit" -n 5 --no-pager; exit 1; }
    echo "$(date +%s.%N) start bus=$bus" >> "$dir/marks-$stamp.txt"
    # marks are written without sudo, from an ssh session.
    chmod 666 "$dir/marks-$stamp.txt"
    ln -sfn "marks-$stamp.txt" "$dir/marks-current.txt"
    echo "capturing usbmon$bus into $dir/capture-$stamp.usbmon"
    ;;
  mark)
    shift
    [[ -e "$dir/marks-current.txt" ]] || { echo "no capture running" >&2; exit 1; }
    echo "$(date +%s.%N) $*" >> "$dir/marks-current.txt"
    echo "marked: $*"
    ;;
  stop)
    [[ $EUID -eq 0 ]] || { echo "run stop with sudo" >&2; exit 1; }
    systemctl stop "$unit" || true
    [[ -e "$dir/marks-current.txt" ]] && echo "$(date +%s.%N) stop" >> "$dir/marks-current.txt"
    rm -f "$dir/marks-current.txt"
    chmod a+r "$dir"/* 2>/dev/null || true
    ls -la "$dir"
    ;;
  *)
    sed -n '2,10p' "$0"
    exit 2
    ;;
esac
