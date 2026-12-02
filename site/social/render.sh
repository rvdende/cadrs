#!/bin/sh
# Renders banner.html to preview.png (1280x640), GitHub's social preview for the repository.
# Upload it by hand: the repository's Settings > General > Social preview (there is no API).
set -e
cd "$(dirname "$0")"
node -e "
const {chromium} = require('playwright');
(async () => {
  const b = await chromium.launch();
  const p = await b.newPage({viewport: {width: 1280, height: 640}, deviceScaleFactor: 1});
  await p.goto('file://' + process.cwd() + '/banner.html');
  await p.evaluate(() => document.fonts.ready);
  await p.screenshot({path: 'preview.png'});
  await b.close();
})();
"
echo "site/social/preview.png"
