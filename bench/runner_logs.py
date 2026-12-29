"""Compare full failure reports. Only on a known green fixture, time summary filters too."""
import argparse
import random
import shutil
import statistics
import subprocess
import tempfile
from pathlib import Path

from release50 import wave


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--rounds", type=int, default=11)
    parser.add_argument("--seed", type=int, default=291780)
    parser.add_argument("--log", type=Path, help="approved test log, in place of the generated cases")
    args = parser.parse_args()
    rng = random.Random(args.seed)
    with tempfile.TemporaryDirectory() as tmp:
        env = dict(PATH="/usr/bin:/bin", HOME=tmp, LC_ALL="en_US.UTF-8")
        log = Path(tmp) / "suite.log"
        for case in (["replay"] if args.log else ["small", "plain", "color"]):
            count = 8 if case == "small" else 32768
            commands = {name: [str(binary.resolve()), "failures", str(log)]
                        for name, binary in (("before", args.before), ("after", args.after))}
            if args.log:
                shutil.copyfile(args.log, log)
                expected = subprocess.check_output(commands["before"], env=env)
            else:
                summary = f"test result: ok. {count} passed; 0 failed\n"
                passed = "\033[32mok\033[0m" if case == "color" else "ok"
                with log.open("w") as out:
                    print(f"running {count} tests", file=out)
                    for i in range(count):
                        print(f"test project::tests::reads_{i} ... {passed}", file=out)
                    out.write(summary)
                expected = summary.encode()
                if case == "plain":
                    commands["grep"] = ["/usr/bin/grep", "^test result:", str(log)]
                    rg = shutil.which("rg")
                    if rg:
                        commands["rg"] = [rg, "^test result:", str(log)]
            for command in commands.values():
                result = subprocess.run(command, env=env, check=True, capture_output=True)
                if result.stdout != expected or result.stderr:
                    raise ValueError(f"unexpected {case} report from {command[0]}")
            for clients in (1, 10, 30):
                times = {key: [] for key in commands}
                for _ in range(args.rounds):
                    for key in rng.sample(list(commands), len(commands)):
                        times[key].append(wave(commands[key], env, clients))
                wins = sum(a < b for a, b in zip(times["after"], times["before"]))
                print(case, log.stat().st_size, clients, f"{wins}/{args.rounds}",
                      {k: round(statistics.median(v), 3) for k, v in times.items()}, flush=True)


if __name__ == "__main__":
    main()
