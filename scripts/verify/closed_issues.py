import json
import re
import subprocess
import sys

CODE = re.compile(r"```.*?```|`[^`\n]*`", re.DOTALL)
WORD = r"(?<![A-Za-z])(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?):?\s+"


def issues_of(text, repository):
    here = re.escape(repository)
    named = re.compile(
        WORD + rf"(?:https://github\.com/{here}/issues/|(?:{here})?#)(\d+)(?![\w/])", re.IGNORECASE)
    return sorted({int(number) for number in named.findall(CODE.sub("", text or ""))})


def gh(*arguments):
    return subprocess.run(["gh", *arguments], capture_output=True, text=True, check=True).stdout


def main(argv):
    repository, number = argv
    pull_request = json.loads(gh("api", f"repos/{repository}/pulls/{number}"))
    if not pull_request["merged"]:
        print(f"closed-issues: #{number} is not merged")
        return 0
    for issue in issues_of(pull_request["body"], repository):
        found = json.loads(gh("api", f"repos/{repository}/issues/{issue}"))
        if found["state"] != "open" or "pull_request" in found:
            print(f"closed-issues: left #{issue}")
            continue
        gh("api", "--method", "POST", f"repos/{repository}/issues/{issue}/comments",
           "--raw-field", f"body=Closed by #{number}, merged into `{pull_request['base']['ref']}`.")
        gh("api", "--method", "PATCH", f"repos/{repository}/issues/{issue}",
           "--raw-field", "state=closed", "--raw-field", "state_reason=completed")
        print(f"closed-issues: closed #{issue}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
