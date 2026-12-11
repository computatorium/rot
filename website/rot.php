<?php

declare(strict_types=1);

ini_set('display_errors', '0');
ini_set('log_errors', '1');

const ROT_SETTINGS = ['url', 'downloads'];
const ROT_NAME = '/^[A-Za-z0-9][A-Za-z0-9._+-]*$/';
const ROT_URL = '#^https?://[A-Za-z0-9.-]+(:[0-9]{1,5})?(/[A-Za-z0-9._~%-]+)*$#';
const ROT_HOST = '/^(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*|\[[0-9A-Fa-f:.]+\])(?::[0-9]{1,5})?$/';

function rot_https_url($value): bool
{
    return is_string($value) && preg_match(ROT_URL, $value) === 1 && strncmp($value, 'https://', 8) === 0;
}

function rot_fail(int $status, string $message): void
{
    http_response_code($status);
    header('Content-Type: text/plain; charset=utf-8');
    header('Cache-Control: no-store');
    header('X-Content-Type-Options: nosniff');
    echo $message, "\n";
    exit;
}

function rot_config(): array
{
    static $config = null;
    if ($config !== null) {
        return $config;
    }
    $file = __DIR__ . '/config.php';
    $config = is_file($file) ? include $file : [];
    if (!is_array($config)) {
        rot_fail(500, 'config.php must return an array; see config.example.php.');
    }
    foreach ($config as $key => $value) {
        if (!in_array($key, ROT_SETTINGS, true)) {
            rot_fail(500, "config.php: unknown setting '$key'; see config.example.php.");
        }
        if ($value === null) {
            unset($config[$key]);
            continue;
        }
        $value = is_string($value) ? rtrim($value, '/') : '';
        if ($key === 'downloads' ? !rot_https_url($value) : !preg_match(ROT_URL, $value)) {
            rot_fail(500, "config.php: '$key' must be a plain " . ($key === 'downloads' ? 'https' : 'http or https') . ' URL; see config.example.php.');
        }
        $config[$key] = $value;
    }
    return $config;
}

function rot_https(): bool
{
    $https = strtolower((string) ($_SERVER['HTTPS'] ?? ''));
    if ($https !== '' && $https !== 'off') {
        return true;
    }
    $forwarded = strtolower(trim(explode(',', (string) ($_SERVER['HTTP_X_FORWARDED_PROTO'] ?? ''))[0]));
    if ($forwarded !== '') {
        return $forwarded === 'https';
    }
    return strtolower((string) ($_SERVER['HTTP_X_FORWARDED_SSL'] ?? '')) === 'on'
        || ($_SERVER['REQUEST_SCHEME'] ?? '') === 'https'
        || (string) ($_SERVER['SERVER_PORT'] ?? '') === '443';
}

function rot_host(bool $https): string
{
    $port = (string) ($_SERVER['SERVER_PORT'] ?? '');
    $server = (string) ($_SERVER['SERVER_NAME'] ?? '');
    if ($server !== '' && $port !== '' && strpos($server, ':') === false) {
        $server .= ':' . $port;
    }
    foreach ([(string) ($_SERVER['HTTP_HOST'] ?? ''), $server] as $host) {
        if ($host !== '' && preg_match(ROT_HOST, $host)) {
            $host = strtolower($host);
            $default = $https ? ':443' : ':80';
            if (substr($host, -strlen($default)) === $default) {
                $host = substr($host, 0, -strlen($default));
            }
            return $host;
        }
    }
    rot_fail(400, 'The request names no valid host.');
    return '';
}

function rot_base_url(int $depth): string
{
    $config = rot_config();
    if (isset($config['url'])) {
        return $config['url'];
    }
    $https = rot_https();
    $path = str_replace('\\', '/', (string) ($_SERVER['SCRIPT_NAME'] ?? '/index.php'));
    for ($i = 0; $i <= $depth; $i++) {
        $path = str_replace('\\', '/', dirname($path));
    }
    $segments = array_filter(explode('/', $path), 'strlen');
    $path = implode('', array_map(function (string $s): string {
        return '/' . rawurlencode($s);
    }, $segments));
    return ($https ? 'https://' : 'http://') . rot_host($https) . $path;
}

function rot_release(): ?array
{
    $file = __DIR__ . '/checksums.json';
    if (!is_file($file)) {
        return null;
    }
    $release = json_decode((string) file_get_contents($file), true);
    $valid = is_array($release)
        && is_string($release['version'] ?? null)
        && preg_match('/^[0-9A-Za-z.+~-]+$/', $release['version'])
        && is_array($release['files'] ?? null)
        && $release['files'] !== [];
    foreach ($valid ? $release['files'] : [] as $name => $file) {
        $valid = $valid
            && preg_match(ROT_NAME, (string) $name)
            && is_string($file['sha256'] ?? null) && preg_match('/^[0-9a-f]{64}$/', $file['sha256'])
            && is_int($file['size'] ?? null) && $file['size'] > 0;
    }
    $downloads = rot_config()['downloads'] ?? ($release['downloads'] ?? null);
    $docs = $release['docs'] ?? null;
    if (!$valid || ($downloads !== null && !rot_https_url($downloads)) || ($docs !== null && !rot_https_url($docs))) {
        rot_fail(500, 'checksums.json is not a Rot release; upload the site folder of a release again.');
    }
    $release['downloads'] = $downloads;
    $release['docs'] = $docs;
    return $release;
}

function rot_here(array $release, string $name): bool
{
    $file = __DIR__ . '/' . $name;
    return is_file($file) && filesize($file) === $release['files'][$name]['size'];
}

function rot_link(array $release, string $name): string
{
    return rot_here($release, $name) || $release['downloads'] === null
        ? rawurlencode($name)
        : $release['downloads'] . '/' . rawurlencode($name);
}

function rot_download_url(array $release, string $name, string $base): string
{
    $here = rot_here($release, $name) && strncmp($base, 'https://', 8) === 0;
    return $here || $release['downloads'] === null
        ? $base . '/' . rawurlencode($name)
        : $release['downloads'] . '/' . rawurlencode($name);
}
