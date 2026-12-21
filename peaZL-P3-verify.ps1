# peaZL-P3-verify.ps1
# Chay o thu muc goc repo (cung cho voi Cargo.toml):
#     powershell -ExecutionPolicy Bypass -File .\peaZL-P3-verify.ps1
# So tung tep nguon voi ban da kiem tra bien dich thanh cong (P3.F, commit f5511ed:
# rustc 1.100.1, dich x86_64-pc-windows-msvc, 0 loi). Tep van ban duoc bam sau khi bo ky tu CR,
# nen khac biet CRLF/LF khong tinh. Chi DOC tep, khong sua gi.
$ErrorActionPreference = 'Stop'

$expected = @'
c067251a16cc418c892912ed5253f20abf8e3b59f547f773006befd20251c002 U .github/workflows/build.yml
1e91b4e390eed02478cb631d63f2a1887eeac2ca339c4870afcef4c265fc953e T Cargo.lock
ae469c5ecbd3e03c15177b4a9b5b011b1828fb8e9070aafa90f69bbd489d9ce7 T Cargo.toml
2baa076388029b45be8f4c9ae6d5c0677dbaf92c3b45926afac9d96b75e13415 U build.rs
9e67d2ee595dc6eb9aa01b958ff5942ad90c40e0bb47ecdc4a1e589a671c0c90 T crates/xim-ctext-patch/Cargo.toml
e973771311b4f97b4a171f4be6d837c8309d2804ba9524676d967450a0515f23 T crates/xim-ctext-patch/src/lib.rs
7173cee50acdcfcd5e9ef59e8a9b0bf99f6850fb04f6e758c3e738e96f727715 T crates/zalo-app/Cargo.toml
26fc36a752789f2a59dfb90e6d2d68ca4a837c3a635e3fb1d8fbb4d1b4b24f49 T crates/zalo-app/src/chat.rs
e58dbcf0bd962271b73c2908b73086e748c1f2d3a64a92070fe7d55e9dc1953e T crates/zalo-app/src/core.rs
c6f069787e32538c545aafcd34250167e19bff0a4ba0b6d5a6b5e4f76e6212ec T crates/zalo-app/src/db.rs
725e5a8a66bc17fd5d8743fd425e8f6ab3c1d8bc2f5a61a526afd0e2deae5ef6 T crates/zalo-app/src/lib.rs
a2188b248db2557dd22f599cd34bad4acc47751ec9d20f68a1e0fe5dbf5f0130 T crates/zalo-app/src/live.rs
e5beb6ba45746744df30d9dbf4e3e642b94187cae7f6b7922fd949d67a5e3c40 T crates/zalo-app/src/media.rs
a631b3588dcdd1667ff7444f3e1bf52300dfe07f17f568d470f61e7a23e4870a T crates/zalo-app/src/rich.rs
4db58fbdecbd64272c943d14acc75e6e932bd7d6af3c19546d4c86a773a35ddb T crates/zalo-app/src/rich/tests.rs
15888c9e0361a1b8e26ec1cbb66a06b202ca8fd3b02ce9d0ab0e398d19ebf346 T crates/zalo-app/src/rtf.rs
5aa9db0c2efe0aa0214bb29a7780b34d3b3025ca58bafd20d14c0a88ae9a9203 T crates/zalo-app/src/session.rs
909872e35b8bb494bcee847e398058d685b3cdb2a3183c669747a431894eb77a T crates/zalo-app/src/stickers.rs
6ef00ec3f94562f404a5ac99c8c880261f29d36fbbcf1e88131df52e60358c4d T crates/zalo-app/src/sync.rs
0ae65681625e4867123615426720b67cbc421b32c2375d9aa6c15053e36958d9 T crates/zalo-app/src/vault.rs
997253a354266b4c3bb41ca655ccb1faba32cd4b344f5da041f22de17fc0510e T crates/zalo-core/Cargo.toml
94098b5b1376d25d2145f7218b4cd0a7ece3e291e6970d2f05a2e575ab9de816 T crates/zalo-core/src/api/mod.rs
854633ac7e8105a6335bdba2430c0351e559549c39f0b351c763339b2b05129e T crates/zalo-core/src/context.rs
f60c675ed8ed41c120782e9fc1f7548cab9cd41a7f61563a9c3741b9fa16466e T crates/zalo-core/src/crypto.rs
d89543410d19cf68a2c23b96f5869e322e35517cf60dccac56f4ec261ab71672 T crates/zalo-core/src/error.rs
e2092e7717b0959707e9e8361cb677ae45096cdf2ca82e42b868f57beeef69dd T crates/zalo-core/src/lib.rs
75e7f83c55581a5ca1473deb298e1285beed9ca7172ae048df28e834f90fdee0 T crates/zalo-core/src/login.rs
fd4c7eab2032369123c2978d80fb3d069b2d7bb64f660b54f221a68933f5cc48 T crates/zalo-core/src/qr.rs
71ef3a82135b9f8be2253f5c8ffb9e78306d1cf21ce244039ed153857acfb99c T crates/zalo-core/src/sync/mod.rs
ce6ce0c7e81e90c54a93ee0438dabb9641072bc8b5dcffd013afd6013e714184 T crates/zalo-core/src/sync/proto.rs
8663c1ce0c198af66d12707f8a9617c2cf449c5227c4ef9eb02331716777e39f T crates/zalo-core/src/sync/zproto.rs
4cd7f01260fbc764c7c704110b7baa815bd4a6ee76762105282bedcbef7f9c73 T crates/zalo-core/src/utils.rs
1ba42a4d27258f21c1cce8bfda3cef21d62a2d5fc7b73642f95391ef73de08f0 T crates/zalo-core/src/webqr.rs
72f130ec1981a53867af65aeae49a67595e8c0eb0c6e5c77fa290f676f4b04b4 T crates/zalo-core/src/ws.rs
81d4f2a513d17b7e3e70875b55d98fae846c8bb172355b35b1e32c6e9c423ca8 T crates/zalo-core/tests/crypto_vectors.rs
77190efa57265b0a921f5878f03b0055e67ee2bedf7ee141f370cf9151229d24 T crates/zalo-core/tests/qr_live.rs
b81b378caafbc25c9d3b94250185c79e528f4665c4c2e5a096fcbc8af0791e68 T src/api.rs
0653cd1c61b278543cd1b12e8e1fe52e0eef6c0fe24ab41f64baa4922f86ebbf T src/app/chat_actions.rs
fd6c39ed48eb397b132d2dd6229dba0d12b0c7a8afde626c36f079631a9e8820 T src/app/events.rs
c02883e95c5f68dc81450c1285760679f296beac3fd939bfc45e34fd8e125a8c T src/app/folder_zip.rs
0624dc8903cb965dbb638640fe1367a78eab5de9c1a5ff3fd864412a52486cea T src/app/media_actions.rs
db4dec4b8a19695728266d76193def5824c43ccf252b9e15353e31ab4488b86c T src/app/media_cache.rs
22c21d16c2aac763cfa6c6f7a81e46d007bacf411d8b6543089107ef93978e1d T src/app/mod.rs
35833c56d9d758f6a3fbdff1157bb17a91feb1cfd8626d096afc42d5eba20596 T src/app/social_actions.rs
4f4682080d85e6db318f3483aa1be80d0b6f4fb3d377b3c5afa268def6fa9c75 T src/app/store.rs
9df86a17b70791e057365c530ab3a2d147e745eafb9992022a4e95670d8a2671 T src/app/sync_actions.rs
d8987c212aad158f142ba1ff9055d3dc0e288672029cc036222cdd0eb95a6733 T src/app/types.rs
e3496260d096f2a2838cba2b39438c2db3cb426cd1e000a4cbb0f5c9f27a885e T src/emoji_shortcode.rs
462c26c6072718e7a884a926d804906bd7e9be3a7d02d2bf63eca7693378d7ad T src/i18n.rs
219eb1a0e2acfe2c601966d5edd40d788ef8e654474aac0163c535cf77610b3b T src/main.rs
33eb8c8887a2128e62cfcc5b1dd2be3c3323b20b93e063d81ae71a62a8620660 T src/reaction.rs
bf9fc598990334d43adbe1f8df7ba669e00438b9bdf65703a4d6d9ec65bfb20f U src/system/appicon.rs
2588791e42bcb54817f6285908104e1b1a648650fb9298c1941ab0e5f6e16d5f T src/system/dock_badge.rs
45b482970e3d4b558c04b9da92010384587f153a8f44ecb96a9abb032ad78cae T src/system/mod.rs
7e8ba27253ec69d85d7ee78255177a4349e11167882e2fe544c54d7634b7cb4b T src/system/notification.rs
3f8d76a56e912dd6f961b7f9646cd645d1af9236cca6d6e1a2d9ebf4ec1dd5c5 T src/system/single_instance.rs
e1e6fd7cc56c8208200dbb5618a7a55bf9413b57ce94abbf0563077c79926a42 T src/system/sound.rs
be898daa1172853b6d6becfc23dffac6dd5442e961e7441894221cd2f5b2a5bb U src/system/tray.rs
83e1cde27ef89046d121580c6947bd225b1da65cd590bcd7c2ecf9c991457c92 T src/system/window_state.rs
a55c1b57a5d58c32d3448af3077e6a5f1a084c6eaaf94a5f902ca8754550a92e T src/system/zalo_emoji_font.rs
2528cfdafb3022fb8b66e2ef988d1a332c0a15f717fa8ed92047614e6d6c8c72 T src/ui/bubbles.rs
9859c545d9f9393ca8657f903dcd365c1ccd101ce7e3628290d34758b8eabd55 T src/ui/chat.rs
e1e72722c4389164c800f192b663f20c5f261edb30c4ba89bd80321ef2e8d191 T src/ui/common.rs
0d6e26855119c39e246b3a117d0b8067342893339e0e65f6cf3f49d7f18886a1 T src/ui/composer.rs
42937de67e112f1fa9987e4e9406b57c88c483aa8f26e754076cc9adbe16fe70 T src/ui/contact_manager.rs
612fc43c6d4c02b03d5359acfe216e7f467e1cd87fdc36496d233ded8dd77123 T src/ui/contacts.rs
7479db4cf157bb013cce2c655b502b6d68c897dc9e1c1ec4830c09e5b905587d T src/ui/icons.rs
8e86920bb79a745abfaaab5f9ac976d3ee1329ed593f7e878e339a9e914d7fa8 T src/ui/info.rs
51de5665c49ed23bdc6df2bdb3cbae6155d885482ea6aa4482facdf32512477d T src/ui/lightbox.rs
24af45c5f36d172b1cb1a1a91c85f2420952d94eef31db45e6dad23bddc8f2e4 T src/ui/link_preview.rs
68ff181e22036f99aaec9e11635ab89142f54d0a656f21b4ae7acc2c046c3692 T src/ui/login.rs
9a94f2a0c3ce2736bbe43bf091726e76f73c49c24c75a37ebe11b2fd7581319c T src/ui/media.rs
8fd52c322751d00026bbefcd81ef5980248f4f63fa2785ee7242fce563c43722 T src/ui/menu.rs
73a13c2b72740b27d9ceebdf01e6b47a87e65709467b468ff326b129adb79fe7 T src/ui/mod.rs
a706cc610ab98820c419c9bea5c19e85c1a2ca5b435ad83f1f736376f56bc2b9 T src/ui/modals.rs
5c283a6ef7e9b16cc4072ef91fcc028e4979eb5929a6c444dac863d6c3ad7816 T src/ui/picker.rs
f5d4334ae846db3dfdf4b6e23de17e28be6f97ab09841784f471c5832e7e5cd2 T src/ui/profile.rs
dea001ef6b7268b65653393e3ca7d6d63fe0c00fe94a74ed9adef7efadcc1a46 T src/ui/rail.rs
d97dfb2d8ca83262352fa87946f9a1ca987437c618c2df73d7befeabade67d91 T src/ui/reaction.rs
11b647c2a7ad179fb418ab17cf1f46add45827828bd9e719dae1c31685755b73 T src/ui/rich.rs
c5a22ddb5fc8e1e0471219d5ec4ec004d09d49b301cbf9ef5e24bf987951b460 T src/ui/rows.rs
70b3266c58ce092e46cdaeb2b5a99774d267fe34b506cd4e0f767d21f308fbd7 T src/ui/send_card_modal.rs
28a469672519c7d39b698596fa3836b079ca4a27d1f45aea8a49d65ae34669ec T src/ui/settings.rs
b9d119dd24599bac15092cfdd3a508aa9d01c516546120f38c8279dbded8d3f5 T src/ui/sidebar.rs
2e5b66207e9af4ecacd763c01c54d6239b24c96d851ae559be7c8a87a8a3dcc9 T src/ui/sidebar_edge.rs
9650a0ad70e94635e3dc7b7a9ecca8da7b3688b867ea7ac94170d2078f5776a4 T src/ui/storage_modal.rs
7f6f82f64feb3418b4905242c0d24a0d6627b2f16405cfb1ab783e2d3af20ee4 T src/ui/theme.rs
'@

$root = (Get-Location).Path
if (-not (Test-Path -LiteralPath (Join-Path $root 'Cargo.toml'))) {
    Write-Host 'LOI: hay chay script nay o thu muc goc repo (cung cho voi Cargo.toml).'
    exit 2
}

$utf8 = New-Object System.Text.UTF8Encoding($false)
$sha = [System.Security.Cryptography.SHA256]::Create()

function Get-Hex([byte[]]$bytes) {
    return ([System.BitConverter]::ToString($bytes)).Replace('-', '').ToLower()
}
function Get-TextHash([string]$path) {
    $t = [System.IO.File]::ReadAllText($path, $utf8)
    $t = $t.Replace("`r", '')
    return (Get-Hex ($sha.ComputeHash($utf8.GetBytes($t))))
}
function Get-BinHash([string]$path) {
    return (Get-Hex ($sha.ComputeHash([System.IO.File]::ReadAllBytes($path))))
}

$ok = 0
$diff = New-Object System.Collections.ArrayList
$missing = New-Object System.Collections.ArrayList
$extra = New-Object System.Collections.ArrayList
$info = New-Object System.Collections.ArrayList
$known = @{}

foreach ($raw in ($expected -split "`n")) {
    $line = $raw.Trim()
    if ($line -eq '') { continue }
    $parts = $line -split ' ', 3
    $hash = $parts[0]
    $kind = $parts[1]
    $rel = $parts[2]
    $known[$rel] = $true
    $full = Join-Path $root $rel
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) {
        if ($kind -eq 'U') { [void]$info.Add('MISSING ' + $rel) } else { [void]$missing.Add($rel) }
        continue
    }
    $h = Get-TextHash $full
    if ($h -eq $hash) { $ok++ }
    elseif ($kind -eq 'U') { [void]$info.Add('DIFF    ' + $rel) }
    else { [void]$diff.Add($rel) }
}

foreach ($d in @('src', 'crates', '.github')) {
    $dp = Join-Path $root $d
    if (-not (Test-Path -LiteralPath $dp)) { continue }
    foreach ($f in (Get-ChildItem -LiteralPath $dp -Recurse -File -Force)) {
        $rel = $f.FullName.Substring($root.Length).TrimStart('\', '/').Replace('\', '/')
        if ($rel -match '(^|/)target/') { continue }
        if (-not $known.ContainsKey($rel)) { [void]$extra.Add($rel) }
    }
}

Write-Host 'peaZL verify - doi chieu voi P3.F (commit f5511ed; rustc 1.100.1, x86_64-pc-windows-msvc: 0 loi)'
Write-Host ('OK: {0} | DIFF: {1} | MISSING: {2} | EXTRA: {3}' -f $ok, $diff.Count, $missing.Count, $extra.Count)
foreach ($x in $diff) { Write-Host ('DIFF    ' + $x) }
foreach ($x in $missing) { Write-Host ('MISSING ' + $x) }
foreach ($x in $extra) { Write-Host ('EXTRA   ' + $x) }
foreach ($x in $info) { Write-Host ('INFO (tep ban tu sua, khac la binh thuong): ' + $x) }
try {
    $g = & git log -1 --format='%h %s'
    if ($g) { Write-Host ('git HEAD: ' + $g) }
} catch { }
if ($diff.Count + $missing.Count + $extra.Count -eq 0) {
    Write-Host 'KET QUA: cay thu muc KHOP hoan toan voi ban da kiem tra.'
} else {
    Write-Host 'KET QUA: co khac biet - hay dan nguyen cac dong DIFF/MISSING/EXTRA o tren.'
}
