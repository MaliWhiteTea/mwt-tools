#!/usr/bin/env bash
# A computer on the hotspot of a phone, simulated with network namespaces (no
# root needed). The shared network answers slower than the detour over the
# phone's internet address, as busy Wi-Fi does. Copies must stay on the shared
# network, and stop when it fails instead of using up mobile data.
#
#     hotspot.sh <the built example "device">
set -euo pipefail
device=$(realpath "$1")
if [ -z "${MWT_INSIDE:-}" ]; then
  user=(--user --map-root-user)
  [ "$EUID" = 0 ] && user=()
  MWT_INSIDE=1 exec unshare "${user[@]}" --net --mount --pid --fork --kill-child "$0" "$device"
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mount -t tmpfs none /run
ip netns add phone
ip netns add pc
ip link add ap0 netns phone type veth peer name wlan0 netns pc
for ns in phone pc; do ip -n $ns link set lo up; done
ip -n phone addr add 10.99.0.1/24 dev ap0
ip -n phone link set ap0 up
ip -n phone link add rmnet0 type dummy
ip -n phone addr add 203.0.113.7/32 dev rmnet0
ip -n phone link set rmnet0 up
ip -n phone route add default dev rmnet0
ip -n pc addr add 10.99.0.2/24 dev wlan0
ip -n pc link set wlan0 up
ip -n pc route add default via 10.99.0.1

# Slow for the shared network, faster for the detour.
slow() { # namespace interface match address
  tc -n "$1" qdisc add dev "$2" root handle 1: prio
  tc -n "$1" qdisc add dev "$2" parent 1:1 netem delay 40ms limit 20000
  tc -n "$1" qdisc add dev "$2" parent 1:2 netem delay 5ms limit 20000
  tc -n "$1" filter add dev "$2" parent 1: protocol ip prio 1 u32 match ip "$3" "$4" flowid 1:2
  tc -n "$1" filter add dev "$2" parent 1: protocol ip prio 2 u32 match u32 0 0 flowid 1:1
}
slow pc wlan0 dst 203.0.113.7
slow phone ap0 src 203.0.113.7
ip netns exec phone nft -f - <<'N'
table inet t {
  counter detour {}
  counter shared {}
  set broken { type ipv4_addr; }
  chain in {
    type filter hook input priority 0;
    ip daddr @broken drop
    ip daddr 203.0.113.7 counter name detour
    ip daddr 10.99.0.1 counter name shared
  }
  chain out {
    type filter hook output priority 0;
    ip saddr 203.0.113.7 counter name detour
    ip saddr 10.99.0.1 counter name shared
  }
}
N
bytes() { ip netns exec phone nft list counter inet t "$1" | sed -n 's/.*bytes //p'; }

run() { # name
  mkdir -p "$work/$1/pc" "$work/$1/phone"
  ip netns exec pc "$device" pc "$work/$1/pc" >"$work/$1/pc.log" 2>&1 &
  pc=$!
  for _ in $(seq 60); do code=$(tail -n 1 "$work/$1/pc.log"); [[ $code == *mwt* ]] && break; sleep 0.5; done
  MWT_METERED=1 timeout 120 ip netns exec phone "$device" phone "$work/$1/phone" "$code" >"$work/$1/phone.log" 2>&1 &
  phone=$!
}
report() {
  echo "--- $1: $(bytes shared) bytes on the shared network, $(bytes detour) on the detour"
  cat "$work/$1/phone.log"
}

run together
wait $phone || { report together; exit 1; }
kill $pc
report together
[ "$(grep -c 'copied: 1, skipped: 0, errors: \[\]' "$work/together/phone.log")" = 2 ]
[ "$(bytes detour)" -lt 1000000 ] || { echo "The copies took the detour."; exit 1; }

before=$(bytes detour)
start=$(bytes shared)
run broken
until [ $(($(bytes shared) - start)) -gt 10000000 ]; do sleep 0.05; kill -0 $phone; done
ip netns exec phone nft add element inet t broken '{ 10.99.0.1 }'
# Only the detour is left.
ip -n phone route change 10.99.0.0/24 dev ap0 src 203.0.113.7
wait $phone || true
kill $pc
report broken
[ $(($(bytes detour) - before)) -lt 5000000 ] || { echo "The copy went on over the detour."; exit 1; }
grep -q "mobil veri\|MobileData" "$work/broken/phone.log"
echo ok
