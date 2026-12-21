# Contributing

Thanks for looking. One thing about this repository changes what a
contribution looks like, so it comes first.

## This repository is published one way

The code is developed elsewhere and published here as one commit per
release. Nothing is pulled back from this repository. So:

- **A pull request opened here cannot be merged here:** the next release
  replaces the files and would run over it.
- **A commit pushed here disappears** at the next release.

This keeps exactly one copy of the code. It is not a judgement about
outside work.

## Bug reports: welcome

Open an issue. Say:

- what you ran (the environment, or at least `CLOCK_K`, the UE count and
  any noise settings);
- which gNB and UEs were on the other end;
- the broker's start lines (`zmq broker up:` and `zmq broker build:`) and
  what it printed around the problem.

Logs from a test network are welcome. **Never post a real SIM's keys or
identity**, and nothing about a real subscriber.

## Changes: as a description

A change described in words, or as a small diff pasted into an issue, is
the most useful thing you can send. If it is taken, it comes back in the
next release. Changes to anything in `docs/CONTRACT.md` need a reason
that covers every script that reads that interface.
