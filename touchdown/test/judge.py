"""Holds what the clients were told against what the new server has.   judge.py CLIENTS NUMBERS"""
import collections
import sys

told = [line.split() for line in open(sys.argv[1]) if line.count(" ") == 2]
there = {int(line) for line in open(sys.argv[2])}
old = [(float(when), int(number)) for when, who, number in told if who == "old"]
new = [(float(when), int(number)) for when, who, number in told if who == "new"]
lost = [number for _, number in old if number not in there]
twice = [number for number, times in collections.Counter(int(number) for *_, number in told).items() if times > 1]
if not new:
    sys.exit(print("the new server confirmed nothing") or 1)
last, first = max(when for when, _ in old), min(when for when, _ in new)
if lost or twice or last > first:
    print(f"{len(lost)} confirmed orders are lost: {lost[:5]}; {len(twice)} numbers were given twice: {twice[:5]}; "
          f"the last order of the old server came {last - first:.1f} s after the first of the new one")
    sys.exit(1)
print(f"all {len(old)} orders that the old server confirmed are on the new one, which confirmed {len(new)} more. No number was "
      f"given twice, and the clients went {first - last:.1f} s without an order")
