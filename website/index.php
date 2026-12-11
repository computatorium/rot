<?php

declare(strict_types=1);

require __DIR__ . '/rot.php';

function h(string $s): string
{
    return htmlspecialchars($s, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8');
}

function human_size(int $bytes): string
{
    foreach ([[1e9, 'GB'], [1e6, 'MB'], [1e3, 'kB']] as [$unit, $name]) {
        if ($bytes >= $unit) {
            return number_format($bytes / $unit, 1, '.', '') . ' ' . $name;
        }
    }
    return "$bytes B";
}

$release = rot_release();
$base = rot_base_url(0);
$docs = $release['docs'] ?? null;
$iso = 'rot-<version>-pc-x86_64-linux.iso';
$files = [];
if ($release !== null) {
    $files = $release['files'];
    uksort($files, function ($a, $b): int {
        return [strncmp((string) $a, 'rot-', 4) !== 0, (string) $a] <=> [strncmp((string) $b, 'rot-', 4) !== 0, (string) $b];
    });
    foreach (array_keys($files) as $name) {
        if (preg_match('/-pc-x86_64-linux\.iso$/', (string) $name)) {
            $iso = (string) $name;
        }
    }
}

$script = <<<'JS'
{
  const live = document.querySelector("[role=status]");
  const say = (text) => {
    live.textContent = "";
    setTimeout(() => (live.textContent = text), 50);
  };
  for (const el of document.querySelectorAll("[data-copy]")) {
    const code = el.querySelector("code") ?? el;
    let timer;
    el.tabIndex = 0;
    el.setAttribute("role", "button");
    if (!el.hasAttribute("aria-label")) el.setAttribute("aria-label", "Copy " + code.textContent.trim());
    const copy = async () => {
      try {
        await navigator.clipboard.writeText(code.textContent.trim());
        getSelection().removeAllRanges();
        el.dataset.copied = "";
        clearTimeout(timer);
        timer = setTimeout(() => delete el.dataset.copied, 1600);
        say("Copied");
      } catch {
        getSelection().selectAllChildren(code);
        say("Selected. Copy it with your keyboard.");
      }
    };
    el.addEventListener("click", copy);
    el.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        copy();
      }
    });
  }
}
JS;

header('Content-Type: text/html; charset=utf-8');
header('Cache-Control: no-cache');
header('Vary: Host, X-Forwarded-Proto');
header('X-Content-Type-Options: nosniff');
header('Referrer-Policy: no-referrer');
header("Content-Security-Policy: default-src 'none'; style-src 'self'; img-src 'self' data:; script-src 'sha256-" . base64_encode(hash('sha256', $script, true)) . "'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'");
?>
<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="theme-color" content="#ffffff" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#000000" media="(prefers-color-scheme: dark)">
<meta name="description" content="Rot makes NixOS more zen, more powerful and more minimalist. One command installs it beside your current system.">
<title>Rot</title>
<link rel="icon" type="image/svg+xml" href="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 16 16'%3E%3Crect width='16' height='16' rx='2.5'/%3E%3Cpath fill='%23fff' fill-rule='evenodd' d='M3 3h10v10H3zm1 1v8h8V4zm4 2 2 2-2 2-2-2z'/%3E%3C/svg%3E">
<link rel="stylesheet" href="style.css">
</head>
<body>
<main>
  <header class="hero">
    <h1 class="mark">
      <svg viewBox="0 0 49 16" role="img" aria-label="Rot">
        <g fill="currentColor" fill-rule="evenodd">
          <path d="M0 0H16V16H0Z M2 2V14H14V2Z"/>
          <path class="gem" d="M8 4L12 8L8 12L4 8Z"/>
          <g transform="translate(21 3)">
            <path d="M0 3H7V5H2V13H0Z"/>
            <path d="M9 3H19V13H9Z M11 5V11H17V5Z"/>
            <path d="M23 0H25V3H28V5H25V11H28V13H23V5H21V3H23Z"/>
          </g>
        </g>
      </svg>
    </h1>
    <p class="line">Rot makes NixOS more zen, more powerful and more minimalist.</p>
    <div class="install">
    <div class="cmd" data-copy>
      <span class="prompt" aria-hidden="true">$</span>
      <code>curl -fsSL <?= h($base) ?>/install <span class="nobr">| sh</span></code>
      <svg class="icon" viewBox="0 0 16 16" aria-hidden="true"><path class="i-copy" d="M5.5 5.5h7v7h-7zM3.5 10.5v-7h7"/><path class="i-done" d="M3 8.5l3.5 3.5L13 4.5"/></svg>
    </div>
    <p class="caption">Apple Silicon Macs and x86-64 PCs. Installs beside your current system, or try it in a <?= $docs === null ? 'virtual machine (docs/vm.md)' : '<a href="' . h($docs . '/vm.md') . '">virtual machine</a>' ?>.</p>
    </div>
    <ul class="tags" aria-label="Features">
      <li>Rollback</li>
      <li>13 desktops</li>
      <li>Apps from other distros</li>
      <li>Plain NixOS</li>
    </ul>
  </header>

  <figure class="shot">
    <img src="screenshot-desktop.png" width="1600" height="1000"
         alt="Placeholder for a screenshot of the Rot desktop.">
  </figure>

  <section class="files" aria-labelledby="downloads">
    <h2 id="downloads"><span>Downloads</span> <span class="version"><?= $release === null ? 'Available at first release' : 'Rot ' . h($release['version']) ?></span></h2>
    <ul>
<?php if ($release === null): ?>
      <li class="pending">Files and their SHA-256 checksums appear here.</li>
<?php endif ?>
<?php foreach ($files as $name => $file): $name = (string) $name ?>
      <li><a href="<?= h(rot_link($release, $name)) ?>" download><?= h($name) ?></a><span class="size"><?= human_size($file['size']) ?></span><code class="sha" data-copy aria-label="Copy the SHA-256 of <?= h($name) ?>"><?php foreach (str_split($file['sha256'], 8) as $group): ?><span><?= $group ?></span><?php endforeach ?></code></li>
<?php endforeach ?>
    </ul>
    <details class="usb">
      <summary>Install from a USB stick</summary>
      <ol>
        <li>Download <code><?= h($iso) ?></code> and compare its SHA-256 with <code>sha256sum</code>.</li>
        <li>Write it to a USB stick. This erases the stick.
          <div class="cmd small" data-copy><code>sudo dd if=<?= h($iso) ?> of=/dev/sdX bs=4M conv=fsync</code></div></li>
        <li>Turn Secure Boot off, start the stick in UEFI mode and follow the installer.</li>
      </ol>
    </details>
  </section>
</main>

<footer>
  <p>Built on NixOS. Logo CC&nbsp;BY-SA&nbsp;4.0.</p>
</footer>

<p class="sr-only" role="status" aria-live="polite"></p>

<script><?= $script ?></script>
</body>
</html>
