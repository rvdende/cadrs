checkout latest main

go to https://github.com/rvdende/cadrs/issues/{$1}

read the full issue and comments.

download any attachments/images.

create a folder ~/work/cadrs/issues/{number}/ and place files/references/notes/images

all work should occur in one cadrs clone folder so we minimize downloads and compile times.

reproduce the issue, create a minimal test that fails. commit this test reproduction.

fix the issue so the test passes and an agent rates the issue resolved as best possible.

ensure this test will run in CI so it will get caught automatically in future.

Include an image/gif in issues/{issue_number}/fix/ with proof it is fixed.

open a PR
