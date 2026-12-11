<?php

// Optional settings for the Rot website. Nothing here is needed: copy this
// file to config.php next to index.php only to change a value.

return [
    // The address of this folder, used in the install command and by the
    // installer. By default it is worked out on every request from the
    // address the visitor used, including http or https and any folder the
    // site sits in. Set it if the server cannot see the real address, for
    // example behind a proxy that changes the host name.
    // 'url' => 'https://example.org/rot',

    // Where release files that are not in this folder are downloaded from.
    // By default: the GitHub release of this version. Files uploaded next to
    // index.php are always served from here instead (the installer uses
    // them only when this site is reached over https).
    // 'downloads' => 'https://mirror.example.org/rot/v0.1.0',
];
