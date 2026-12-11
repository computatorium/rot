<?php

declare(strict_types=1);

require dirname(__DIR__) . '/rot.php';

$release = rot_release();
$template = @file_get_contents(__DIR__ . '/install.sh');
if ($release === null || $template === false) {
    rot_fail(503, 'No Rot release is published here yet.');
}
$base = rot_base_url(1);
$script = preg_replace_callback(
    '/@rot:(site|url:([A-Za-z0-9][A-Za-z0-9._+-]*))@/',
    function (array $m) use ($release, $base): string {
        if ($m[1] === 'site') {
            return $base;
        }
        if (!isset($release['files'][$m[2]])) {
            rot_fail(500, "The installer downloads {$m[2]}, which checksums.json does not list; upload the site folder of a release again.");
        }
        return rot_download_url($release, $m[2], $base);
    },
    $template
);
if ($script === null || strpos($script, '@rot:') !== false) {
    rot_fail(500, 'The installer template is damaged; upload the site folder of a release again.');
}

header('Content-Type: text/plain; charset=utf-8');
header('Content-Disposition: inline; filename="install.sh"');
header('Cache-Control: no-store');
header('X-Content-Type-Options: nosniff');
echo $script;
