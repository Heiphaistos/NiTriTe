use crate::utils::ps::PsEsc;
use serde::Serialize;
use std::process::Command;
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use crate::maintenance::commands::decode_output;

/// Valide un nom d'hôte ou une adresse IP.
/// Autorise : lettres, chiffres, tirets, points, deux-points (IPv6), crochets.
/// Bloque tout le reste (injection PowerShell, backticks, $, etc.)
fn validate_host(host: &str) -> Result<String, String> {
    let h = host.trim().to_string();
    if h.is_empty() {
        return Err("Hôte vide".into());
    }
    if h.len() > 255 {
        return Err(format!("Hôte trop long ({} caractères, max 255)", h.len()));
    }
    let valid = h.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']' | '_'));
    if !valid {
        return Err(format!("Caractères invalides dans l'hôte: {}", h));
    }
    Ok(h)
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PingDiagResult {
    pub host: String, pub success: bool, pub avg_ms: f64, pub min_ms: f64,
    pub max_ms: f64, pub packets_sent: u32, pub packets_received: u32, pub loss_percent: f64,
}
#[derive(Debug, Clone, Serialize, Default)]
pub struct TracertHop { pub hop: u32, pub address: String, pub ms: f64 }

#[derive(Debug, Clone, Serialize, Default)]
pub struct DnsResult { pub host: String, pub records: Vec<String>, pub query_type: String, pub success: bool }

#[derive(Debug, Clone, Serialize, Default)]
pub struct IpConfigAdapter {
    pub name: String, pub ipv4: String, pub ipv6: String, pub prefix_len: u32,
    pub gateway: String, pub dns_servers: Vec<String>, pub mac: String, pub dhcp_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ArpEntry { pub ip: String, pub mac: String, pub entry_type: String, pub interface: String }

#[derive(Debug, Clone, Serialize, Default)]
pub struct RouteEntry {
    pub network: String, pub netmask: String, pub gateway: String,
    pub interface: String, pub metric: u32,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PortScanResult { pub port: u16, pub open: bool, pub service: String }

#[derive(Debug, Clone, Serialize, Default)]
pub struct WifiNetwork {
    pub ssid: String, pub bssid: String, pub signal_percent: u32,
    pub channel: String, pub auth: String, pub encryption: String, pub band: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct OpenPort {
    pub protocol: String, pub local_address: String, pub local_port: u16,
    pub remote_address: String, pub state: String, pub pid: u32, pub process: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct HttpCheckResult {
    pub url: String, pub status_code: u32, pub status_text: String,
    pub headers: Vec<String>, pub time_ms: u64, pub success: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct NetShareEntry { pub name: String, pub path: String, pub comment: String, pub host: String }

// ─── Ping ──────────────────────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn run_ping(host: String, count: u32) -> PingDiagResult {
    tokio::task::spawn_blocking(move || run_ping_blocking(host, count))
        .await
        .unwrap_or_default()
}

fn run_ping_blocking(host: String, count: u32) -> PingDiagResult {
    let count = count.clamp(1, 10);
    let h = match validate_host(&host) {
        Ok(h) => h,
        Err(e) => { tracing::warn!("run_ping: {}", e); return PingDiagResult::default(); }
    };
    // Repli échec en JSON valide : l'ancien littéral `'@{\"s\":false…}'` (préfixe
    // @ + backslashes littéraux d'une raw string Rust) n'était jamais parseable →
    // un ping échoué affichait loss 0% (défaut) au lieu de 100%.
    let ps = format!(
        r#"try {{ $r = Test-Connection '{host}' -Count {count} -ErrorAction SilentlyContinue; if ($r) {{ $t = @($r | Select-Object -ExpandProperty ResponseTime); @{{s=$true;avg=[math]::Round(($t|Measure-Object -Average).Average,1);min=[math]::Round(($t|Measure-Object -Minimum).Minimum,1);max=[math]::Round(($t|Measure-Object -Maximum).Maximum,1);sent={count};recv=$t.Count;loss=[math]::Round((({count}-$t.Count)/{count})*100,1)}} | ConvertTo-Json -Compress }} else {{ '{{"s":false,"avg":0,"min":0,"max":0,"sent":{count},"recv":0,"loss":100}}' }} }} catch {{ '{{"s":false,"avg":0,"min":0,"max":0,"sent":{count},"recv":0,"loss":100}}' }}"#,
        host = h, count = count
    );
    #[cfg(target_os = "windows")]
    {
        // Délai borné : Test-Connection / Resolve-DnsName sans réponse ne gèlent plus
        let o = crate::maintenance::commands::execute_system_command("powershell", &["-NoProfile","-NonInteractive","-Command",&ps], 60);
        if let Ok(o) = o {
            let t = o.stdout.trim().trim_matches('\'');
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
                return PingDiagResult { host: h, success: v["s"].as_bool().unwrap_or(false), avg_ms: v["avg"].as_f64().unwrap_or(0.0), min_ms: v["min"].as_f64().unwrap_or(0.0), max_ms: v["max"].as_f64().unwrap_or(0.0), packets_sent: v["sent"].as_u64().unwrap_or(count as u64) as u32, packets_received: v["recv"].as_u64().unwrap_or(0) as u32, loss_percent: v["loss"].as_f64().unwrap_or(100.0) };
            }
        }
    }
    PingDiagResult { host: h, ..Default::default() }
}

// ─── Traceroute ────────────────────────────────────────────────────────────────
// Anti-freeze : tracert est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn run_traceroute(host: String) -> Vec<TracertHop> {
    tokio::task::spawn_blocking(move || run_traceroute_blocking(host))
        .await
        .unwrap_or_default()
}

fn run_traceroute_blocking(host: String) -> Vec<TracertHop> {
    let h = match validate_host(&host) {
        Ok(h) => h,
        Err(e) => { tracing::warn!("run_traceroute: {}", e); return vec![]; }
    };
    // tracert direct (sans cmd.exe). -d : pas de résolution inverse de chaque
    // saut (plusieurs secondes par saut) ; délai global borné à 120 s.
    #[cfg(target_os = "windows")]
    {
        if let Ok(o) = crate::maintenance::commands::execute_system_command("tracert", &["-d", "-h", "20", "-w", "1000", &h], 120) {
            return parse_tracert(&o.stdout);
        }
    }
    vec![]
}

/// Lignes « N  t1 ms  t2 ms  t3 ms  adresse » (FR et EN). Le temps retenu est
/// le premier aller-retour mesuré (« <1 » = 1 ms) ; l'ancien code prenait le
/// premier nombre de la ligne, c'est-à-dire le NUMÉRO DU SAUT.
fn parse_tracert(text: &str) -> Vec<TracertHop> {
    let mut hops = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(hop_num) = parts.first().and_then(|p| p.parse::<u32>().ok()) else { continue };
        if parts.len() < 2 { continue; }
        let addr = parts.last().map(|a| a.trim_matches(|c| c == '[' || c == ']'))
            .filter(|a| a.parse::<std::net::IpAddr>().is_ok())
            .unwrap_or("*");
        let ms = parts[1..].iter()
            .find_map(|s| s.trim_end_matches("ms").trim_start_matches('<').parse::<f64>().ok())
            .unwrap_or(0.0);
        hops.push(TracertHop { hop: hop_num, address: addr.to_string(), ms });
    }
    hops
}

// ─── DNS Lookup ────────────────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn run_nslookup(host: String, record_type: String, dns_server: Option<String>) -> DnsResult {
    tokio::task::spawn_blocking(move || run_nslookup_blocking(host, record_type, dns_server))
        .await
        .unwrap_or_default()
}

fn run_nslookup_blocking(host: String, record_type: String, dns_server: Option<String>) -> DnsResult {
    let h = match validate_host(&host) {
        Ok(h) => h,
        Err(e) => { tracing::warn!("run_nslookup: {}", e); return DnsResult::default(); }
    };
    let rtype = match record_type.to_uppercase().as_str() {
        "A"|"AAAA"|"MX"|"NS"|"TXT"|"CNAME"|"SOA"|"PTR"|"SRV" => record_type.to_uppercase(),
        _ => "A".to_string(),
    };
    let server_arg = match &dns_server {
        Some(s) if !s.is_empty() => match validate_host(s) {
            Ok(validated) => format!(" -Server '{}'", validated),
            Err(_) => String::new(),
        },
        _ => String::new(),
    };
    // Même correctif que run_ping : repli échec en JSON valide (l'ancien littéral
    // `'@{\"ok\":false…}'` ne se parsait jamais côté Rust).
    let ps = format!(r#"try {{ $r = Resolve-DnsName '{host}' -Type {rtype}{server_arg} -ErrorAction SilentlyContinue; if ($r) {{ $recs = @($r | ForEach-Object {{ if($_.IPAddress){{[string]$_.IPAddress}}elseif($_.NameHost){{[string]$_.NameHost}}elseif($_.Exchange){{[string]$_.Exchange}}elseif($_.Strings){{$_.Strings -join ' '}}else{{[string]$_.Name}} }}); @{{ok=$true;recs=$recs;qt='{rtype}'}} | ConvertTo-Json -Compress }} else {{ '{{"ok":false,"recs":[],"qt":"{rtype}"}}' }} }} catch {{ '{{"ok":false,"recs":[],"qt":"{rtype}"}}' }}"#, host=h, rtype=rtype, server_arg=server_arg);
    #[cfg(target_os = "windows")]
    {
        // Délai borné : Test-Connection / Resolve-DnsName sans réponse ne gèlent plus
        let o = crate::maintenance::commands::execute_system_command("powershell", &["-NoProfile","-NonInteractive","-Command",&ps], 60);
        if let Ok(o) = o {
            let t = o.stdout.trim().trim_matches('\'');
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
                let records = v["recs"].as_array().map(|a| a.iter().filter_map(|r| r.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
                return DnsResult { host: h, records, query_type: rtype, success: v["ok"].as_bool().unwrap_or(false) };
            }
        }
    }
    DnsResult { host: h, query_type: rtype, ..Default::default() }
}

// ─── IP Config ─────────────────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn get_ip_config() -> Vec<IpConfigAdapter> {
    tokio::task::spawn_blocking(get_ip_config_blocking)
        .await
        .unwrap_or_default()
}

fn get_ip_config_blocking() -> Vec<IpConfigAdapter> {
    let ps = r#"
$OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$result = @(Get-NetAdapter -ErrorAction SilentlyContinue | Where-Object { $_.Status -eq 'Up' } | ForEach-Object {
    $a = $_
    $ip4 = Get-NetIPAddress -InterfaceIndex $a.ifIndex -AddressFamily IPv4 -EA SilentlyContinue | Select-Object -First 1
    $ip6 = Get-NetIPAddress -InterfaceIndex $a.ifIndex -AddressFamily IPv6 -EA SilentlyContinue | Where-Object { $_.PrefixOrigin -ne 'WellKnown' } | Select-Object -First 1
    $gw  = (Get-NetRoute -InterfaceIndex $a.ifIndex -DestinationPrefix '0.0.0.0/0' -EA SilentlyContinue | Sort-Object RouteMetric | Select-Object -First 1).NextHop
    $dns = @(Get-DnsClientServerAddress -InterfaceIndex $a.ifIndex -EA SilentlyContinue | Select-Object -ExpandProperty ServerAddresses | Where-Object { $_ -notlike 'fec0:0:0:ffff::*' })
    $dhcp = (Get-NetIPInterface -InterfaceIndex $a.ifIndex -AddressFamily IPv4 -EA SilentlyContinue).Dhcp
    @{ name=$a.InterfaceDescription; ipv4=if($ip4){[string]$ip4.IPAddress}else{''}; ipv6=if($ip6){[string]$ip6.IPAddress}else{''}; plen=if($ip4){[int]$ip4.PrefixLength}else{0}; gw=if($gw){[string]$gw}else{''}; dns=$dns; mac=[string]$a.MacAddress; dhcp=($dhcp -eq 'Enabled') }
})
$result | ConvertTo-Json -Depth 4 -Compress
"#;
    #[cfg(target_os = "windows")]
    {
        let o = crate::maintenance::commands::execute_system_command("powershell", &["-NoProfile","-NonInteractive","-Command",ps], 60);
        if let Ok(o) = o {
            let t = o.stdout.trim();
            let arr_t = if t.starts_with('{') { format!("[{}]",t) } else { t.to_string() };
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&arr_t) {
                return arr.iter().map(|a| IpConfigAdapter {
                    name: a["name"].as_str().unwrap_or("").to_string(), ipv4: a["ipv4"].as_str().unwrap_or("").to_string(), ipv6: a["ipv6"].as_str().unwrap_or("").to_string(), prefix_len: a["plen"].as_u64().unwrap_or(0) as u32, gateway: a["gw"].as_str().unwrap_or("").to_string(),
                    dns_servers: a["dns"].as_array().map(|d| d.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).collect()).unwrap_or_default(),
                    mac: a["mac"].as_str().unwrap_or("").to_string(), dhcp_enabled: a["dhcp"].as_bool().unwrap_or(false),
                }).collect();
            }
        }
    }
    vec![]
}

// ─── Table ARP ─────────────────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn get_arp_table() -> Vec<ArpEntry> {
    tokio::task::spawn_blocking(get_arp_table_blocking)
        .await
        .unwrap_or_default()
}

fn get_arp_table_blocking() -> Vec<ArpEntry> {
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("arp").args(["-a"]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let text = decode_output(&o.stdout);
            let mut entries = Vec::new();
            let mut current_if = String::new();
            for line in text.lines() {
                let line = line.trim();
                // "Interface" et pas "Interface:" : le FR insère un espace avant les
                // deux-points ("Interface : ..."). L'extraction via split(':') gère les deux.
                if line.starts_with("Interface") {
                    current_if = line.split(':').nth(1).unwrap_or("").trim().split("---").next().unwrap_or("").trim().to_string();
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 3 && (parts[0].contains('.') || parts[0].contains(':')) {
                    let mac = parts[1];
                    if mac.len() >= 11 && (mac.contains('-') || mac.contains(':')) {
                        entries.push(ArpEntry { ip: parts[0].to_string(), mac: mac.to_string(), entry_type: parts[2].to_string(), interface: current_if.clone() });
                    }
                }
            }
            return entries;
        }
    }
    vec![]
}

// ─── Table de routage ──────────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn get_route_table() -> Vec<RouteEntry> {
    tokio::task::spawn_blocking(get_route_table_blocking)
        .await
        .unwrap_or_default()
}

fn get_route_table_blocking() -> Vec<RouteEntry> {
    let ps = r#"
@(Get-NetRoute -ErrorAction SilentlyContinue | ForEach-Object {
    @{ net=$_.DestinationPrefix; gw=[string]$_.NextHop; iface=[string]$_.InterfaceAlias; metric=[int]$_.RouteMetric }
}) | ConvertTo-Json -Compress
"#;
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("powershell").args(["-NoProfile","-NonInteractive","-Command",ps]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let t = crate::maintenance::commands::decode_output(&o.stdout); let t = t.trim();
            let arr_t = if t.starts_with('{') { format!("[{}]",t) } else { t.to_string() };
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&arr_t) {
                return arr.iter().map(|r| {
                    let net = r["net"].as_str().unwrap_or("").to_string();
                    let (network, netmask) = if net.contains('/') {
                        let p: Vec<&str> = net.splitn(2,'/').collect();
                        (p[0].to_string(), p.get(1).unwrap_or(&"").to_string())
                    } else { (net, String::new()) };
                    RouteEntry { network, netmask, gateway: r["gw"].as_str().unwrap_or("").to_string(), interface: r["iface"].as_str().unwrap_or("").to_string(), metric: r["metric"].as_u64().unwrap_or(0) as u32 }
                }).collect();
            }
        }
    }
    vec![]
}

// ─── Scan de ports ─────────────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn scan_ports(host: String, ports: Vec<u16>) -> Vec<PortScanResult> {
    tokio::task::spawn_blocking(move || scan_ports_blocking(host, ports))
        .await
        .unwrap_or_default()
}

fn scan_ports_blocking(host: String, ports: Vec<u16>) -> Vec<PortScanResult> {
    let h = match validate_host(&host) {
        Ok(h) => h,
        Err(e) => { tracing::warn!("scan_ports: {}", e); return vec![]; }
    };
    let ports_limited: Vec<u16> = ports.into_iter().take(100).collect();
    let ports_str: Vec<String> = ports_limited.iter().map(|p| p.to_string()).collect();
    let ports_joined = ports_str.join(",");
    let ps = format!(r#"
$results = @()
$ports = @({ports})
foreach ($p in $ports) {{
    $tcp = $null
    try {{
        $tcp = New-Object System.Net.Sockets.TcpClient
        $conn = $tcp.BeginConnect('{host}', $p, $null, $null)
        $wait = $conn.AsyncWaitHandle.WaitOne(500, $false)
        if ($wait -and -not $tcp.Client.Connected) {{ $wait = $false }}
        if ($wait) {{ try {{ $tcp.EndConnect($conn) }} catch {{ $wait = $false }} }}
    }} catch {{ $wait = $false }}
    finally {{ if ($tcp) {{ $tcp.Close() }} }}
    $results += @{{ port=$p; open=$wait }}
}}
$results | ConvertTo-Json -Compress
"#, host=h, ports=ports_joined);
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("powershell").args(["-NoProfile","-NonInteractive","-Command",&ps]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let t = crate::maintenance::commands::decode_output(&o.stdout); let t = t.trim();
            let arr_t = if t.starts_with('{') { format!("[{}]",t) } else { t.to_string() };
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&arr_t) {
                return arr.iter().map(|r| {
                    let port = r["port"].as_u64().unwrap_or(0) as u16;
                    let open = r["open"].as_bool().unwrap_or(false);
                    let service = known_service(port);
                    PortScanResult { port, open, service }
                }).collect();
            }
        }
    }
    vec![]
}

fn known_service(port: u16) -> String {
    match port {
        21=>"FTP",22=>"SSH",23=>"Telnet",25=>"SMTP",53=>"DNS",80=>"HTTP",110=>"POP3",
        143=>"IMAP",443=>"HTTPS",445=>"SMB",3306=>"MySQL",3389=>"RDP",5432=>"PostgreSQL",
        5900=>"VNC",6379=>"Redis",8080=>"HTTP-Alt",8443=>"HTTPS-Alt",27017=>"MongoDB",
        135=>"RPC",139=>"NetBIOS",389=>"LDAP",636=>"LDAPS",993=>"IMAPS",995=>"POP3S",
        1433=>"MSSQL",1521=>"Oracle",5985=>"WinRM",5986=>"WinRM-S",_=>"",
    }.to_string()
}

// ─── Réseaux WiFi proches ──────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn get_wifi_networks() -> Vec<WifiNetwork> {
    tokio::task::spawn_blocking(get_wifi_networks_blocking)
        .await
        .unwrap_or_default()
}

fn get_wifi_networks_blocking() -> Vec<WifiNetwork> {
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("netsh").args(["wlan","show","networks","mode=bssid"]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let text = decode_output(&o.stdout);
            let mut networks: Vec<WifiNetwork> = Vec::new();
            let mut current = WifiNetwork::default();
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with("SSID") && !line.starts_with("BSSID") {
                    if !current.ssid.is_empty() { networks.push(current.clone()); }
                    current = WifiNetwork::default();
                    current.ssid = line.split_once(':').map(|x| x.1).unwrap_or("").trim().to_string();
                } else if line.starts_with("BSSID") {
                    current.bssid = line.split_once(':').map(|x| x.1).unwrap_or("").trim().to_string();
                } else if line.to_lowercase().starts_with("signal") {
                    let v = line.split_once(':').map(|x| x.1).unwrap_or("0%").trim().trim_end_matches('%').parse::<u32>().unwrap_or(0);
                    current.signal_percent = v;
                } else if { let l = line.to_lowercase(); l.starts_with("channel") || l.starts_with("canal") } {
                    // netsh est localisé : accepter les libellés FR en plus des EN.
                    current.channel = line.split_once(':').map(|x| x.1).unwrap_or("").trim().to_string();
                } else if { let l = line.to_lowercase(); l.contains("authentication") || l.contains("authentif") } {
                    current.auth = line.split_once(':').map(|x| x.1).unwrap_or("").trim().to_string();
                } else if { let l = line.to_lowercase(); l.contains("cipher") || l.contains("chiffrement") } {
                    current.encryption = line.split_once(':').map(|x| x.1).unwrap_or("").trim().to_string();
                } else if { let l = line.to_lowercase(); l.contains("radio type") || l.contains("type de radio") } {
                    current.band = line.split_once(':').map(|x| x.1).unwrap_or("").trim().to_string();
                }
            }
            if !current.ssid.is_empty() { networks.push(current); }
            networks.sort_by_key(|a| std::cmp::Reverse(a.signal_percent));
            return networks;
        }
    }
    vec![]
}

// ─── Ports ouverts locaux (netstat) ───────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn get_local_open_ports() -> Vec<OpenPort> {
    tokio::task::spawn_blocking(get_local_open_ports_blocking)
        .await
        .unwrap_or_default()
}

fn get_local_open_ports_blocking() -> Vec<OpenPort> {
    let ps = r#"
$procs = @{}; Get-Process | ForEach-Object { $procs[[string]$_.Id] = $_.ProcessName }
@(Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | ForEach-Object {
    $pid_s = [string]$_.OwningProcess
    @{ proto='TCP'; local=[string]$_.LocalAddress; port=[int]$_.LocalPort; remote=[string]$_.RemoteAddress; state=[string]$_.State; pid=$_.OwningProcess; proc=if($procs[$pid_s]){$procs[$pid_s]}else{''} }
}) | ConvertTo-Json -Compress
"#;
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("powershell").args(["-NoProfile","-NonInteractive","-Command",ps]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let t = crate::maintenance::commands::decode_output(&o.stdout); let t = t.trim();
            let arr_t = if t.starts_with('{') { format!("[{}]",t) } else { t.to_string() };
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&arr_t) {
                return arr.iter().map(|r| OpenPort {
                    protocol: r["proto"].as_str().unwrap_or("TCP").to_string(),
                    local_address: r["local"].as_str().unwrap_or("").to_string(),
                    local_port: r["port"].as_u64().unwrap_or(0) as u16,
                    remote_address: r["remote"].as_str().unwrap_or("").to_string(),
                    state: r["state"].as_str().unwrap_or("").to_string(),
                    pid: r["pid"].as_u64().unwrap_or(0) as u32,
                    process: r["proc"].as_str().unwrap_or("").to_string(),
                }).collect();
            }
        }
    }
    vec![]
}

/// Valide une URL pour check_http : uniquement http:// ou https://, rejette file/ftp/UNC.
fn validate_http_url(url: &str) -> Result<String, String> {
    let u = url.trim();
    if u.is_empty() {
        return Err("URL vide".into());
    }
    let lower = u.to_lowercase();
    // Schémas interdits
    if lower.starts_with("file://") || lower.starts_with("ftp://")
        || lower.starts_with("\\\\") || lower.starts_with("//")
    {
        return Err(format!("Schéma d'URL non autorisé (file/ftp/UNC interdit): {}", u));
    }
    // Seuls http et https sont acceptés
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(format!("L'URL doit commencer par http:// ou https://, reçu: {}", u));
    }
    // Échappement des apostrophes pour PowerShell (simple quote → deux single quotes)
    let escaped = u.ps_esc();
    Ok(escaped)
}

// ─── Vérification HTTP/HTTPS ───────────────────────────────────────────────────
// Anti-freeze : la requête HTTP est bloquante — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn check_http(url: String) -> HttpCheckResult {
    tokio::task::spawn_blocking(move || check_http_blocking(url))
        .await
        .unwrap_or_default()
}

fn check_http_blocking(url: String) -> HttpCheckResult {
    let url_clean = match validate_http_url(&url) {
        Ok(u) => u,
        Err(e) => {
            tracing::warn!("check_http: {}", e);
            return HttpCheckResult { url, ..Default::default() };
        }
    };
    let ps = format!(r#"
try {{
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $req = [System.Net.HttpWebRequest]::Create('{url}')
    $req.Method = 'HEAD'; $req.Timeout = 8000; $req.AllowAutoRedirect = $true
    $resp = $req.GetResponse()
    $sw.Stop()
    $headers = @($resp.Headers.AllKeys | ForEach-Object {{ "$($_): $($resp.Headers[$_])" }})
    @{{ ok=$true; code=[int]$resp.StatusCode; text=[string]$resp.StatusDescription; ms=$sw.ElapsedMilliseconds; hdrs=$headers }} | ConvertTo-Json -Compress
    $resp.Close()
}} catch [System.Net.WebException] {{
    $c = 0; $t = $_.Exception.Message
    if ($_.Exception.Response) {{ $c = [int]$_.Exception.Response.StatusCode; $t = [string]$_.Exception.Response.StatusDescription }}
    @{{ ok=$false; code=$c; text=$t; ms=0; hdrs=@() }} | ConvertTo-Json -Compress
}} catch {{
    @{{ ok=$false; code=0; text=$_.Exception.Message; ms=0; hdrs=@() }} | ConvertTo-Json -Compress
}}"#, url=url_clean);
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("powershell").args(["-NoProfile","-NonInteractive","-Command",&ps]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let t = crate::maintenance::commands::decode_output(&o.stdout);
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.trim()) {
                return HttpCheckResult {
                    url: url,
                    status_code: v["code"].as_u64().unwrap_or(0) as u32,
                    status_text: v["text"].as_str().unwrap_or("").to_string(),
                    headers: v["hdrs"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).collect()).unwrap_or_default(),
                    time_ms: v["ms"].as_u64().unwrap_or(0),
                    success: v["ok"].as_bool().unwrap_or(false),
                };
            }
        }
    }
    HttpCheckResult { url, ..Default::default() }
}

// ─── Partages réseau ───────────────────────────────────────────────────────────
// Anti-freeze : PowerShell est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn get_net_shares(host: String) -> Vec<NetShareEntry> {
    tokio::task::spawn_blocking(move || get_net_shares_blocking(host))
        .await
        .unwrap_or_default()
}

fn get_net_shares_blocking(host: String) -> Vec<NetShareEntry> {
    let h = match validate_host(&host) {
        Ok(h) => h,
        Err(e) => { tracing::warn!("get_net_shares: {}", e); return vec![]; }
    };
    let ps = format!(r#"
$OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
try {{
    $shares = @(Get-WmiObject -ComputerName '{host}' Win32_Share -EA SilentlyContinue |
        ForEach-Object {{ @{{ name=[string]$_.Name; path=[string]$_.Path; comment=[string]$_.Description; host='{host}' }} }})
    $shares | ConvertTo-Json -Compress
}} catch {{ '[]' }}"#, host=h);
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("powershell").args(["-NoProfile","-NonInteractive","-Command",&ps]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let t = crate::maintenance::commands::decode_output(&o.stdout); let t = t.trim();
            let arr_t = if t.starts_with('{') { format!("[{}]",t) } else { t.to_string() };
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&arr_t) {
                return arr.iter().map(|r| NetShareEntry {
                    name: r["name"].as_str().unwrap_or("").to_string(),
                    path: r["path"].as_str().unwrap_or("").to_string(),
                    comment: r["comment"].as_str().unwrap_or("").to_string(),
                    host: h.clone(),
                }).collect();
            }
        }
    }
    vec![]
}

// ─── Test vitesse simple ───────────────────────────────────────────────────────
#[derive(Debug, Clone, Serialize, Default)]
pub struct BandwidthResult { pub download_mbps: f64, pub latency_ms: f64, pub test_host: String, pub success: bool }

// Anti-freeze : le test réseau est bloquant — jamais inline sur le thread de commande.
#[tauri::command]
pub async fn test_bandwidth() -> BandwidthResult {
    tokio::task::spawn_blocking(test_bandwidth_blocking)
        .await
        .unwrap_or_default()
}

fn test_bandwidth_blocking() -> BandwidthResult {
    // Download 50MB from Cloudflare speed test server (accurate on high-speed connections)
    let ps = r#"
try {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $ping = [math]::Round((Test-Connection '1.1.1.1' -Count 2 -ErrorAction SilentlyContinue | Measure-Object ResponseTime -Average).Average, 1)
    $sw2 = [System.Diagnostics.Stopwatch]::StartNew()
    $wc = New-Object System.Net.WebClient
    $data = $wc.DownloadData('https://speed.cloudflare.com/__down?bytes=50000000')
    $sw2.Stop()
    $mb = $data.Length / 1048576
    $secs = $sw2.Elapsed.TotalSeconds
    $mbps = [math]::Round($mb / $secs * 8, 2)
    @{ ok=$true; mbps=$mbps; lat=$ping; host='speed.cloudflare.com' } | ConvertTo-Json -Compress
} catch {
    @{ ok=$false; mbps=0; lat=0; host='speed.cloudflare.com' } | ConvertTo-Json -Compress
}"#;
    #[cfg(target_os = "windows")]
    {
        let o = Command::new("powershell").args(["-NoProfile","-NonInteractive","-Command",ps]).creation_flags(0x08000000).output();
        if let Ok(o) = o {
            let t = crate::maintenance::commands::decode_output(&o.stdout);
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(t.trim()) {
                return BandwidthResult { download_mbps: v["mbps"].as_f64().unwrap_or(0.0), latency_ms: v["lat"].as_f64().unwrap_or(0.0), test_host: v["host"].as_str().unwrap_or("").to_string(), success: v["ok"].as_bool().unwrap_or(false) };
            }
        }
    }
    BandwidthResult::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── validate_host ──────────────────────────────────────────────────────────
    #[test]
    fn validate_host_accepts_hostname() {
        assert!(validate_host("google.com").is_ok());
        assert!(validate_host("8.8.8.8").is_ok());
        assert!(validate_host("my-server.local").is_ok());
    }

    #[test]
    fn validate_host_rejects_empty() {
        assert!(validate_host("").is_err());
        assert!(validate_host("   ").is_err());
    }

    #[test]
    fn validate_host_rejects_too_long() {
        let long = "a".repeat(256);
        assert!(validate_host(&long).is_err());
    }

    #[test]
    fn validate_host_rejects_shell_injection() {
        assert!(validate_host("host; rm -rf /").is_err());
        assert!(validate_host("host | net user").is_err());
        assert!(validate_host("$(whoami)").is_err());
        assert!(validate_host("host & calc").is_err());
    }

    #[test]
    fn validate_host_accepts_ipv6_bracket() {
        assert!(validate_host("[::1]").is_ok());
        assert!(validate_host("[2001:db8::1]").is_ok());
    }

    // ── validate_http_url ──────────────────────────────────────────────────────
    #[test]
    fn validate_http_url_accepts_http_https() {
        assert!(validate_http_url("https://example.com").is_ok());
        assert!(validate_http_url("http://192.168.1.1").is_ok());
    }

    #[test]
    fn validate_http_url_rejects_empty() {
        assert!(validate_http_url("").is_err());
    }

    #[test]
    fn validate_http_url_rejects_file_ftp_unc() {
        assert!(validate_http_url("file:///etc/passwd").is_err());
        assert!(validate_http_url("ftp://server").is_err());
        assert!(validate_http_url("\\\\server\\share").is_err());
        assert!(validate_http_url("//server/share").is_err());
    }

    #[test]
    fn validate_http_url_rejects_no_scheme() {
        assert!(validate_http_url("example.com").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
    }

    #[test]
    fn validate_http_url_escapes_single_quotes() {
        let r = validate_http_url("https://example.com/path'test").unwrap();
        // single quote is doubled for PowerShell safety
        assert!(r.contains("''test"), "Expected '' escaping, got: {}", r);
    }

    // ── traceroute : tests sur le vrai parseur (parse_tracert) ─────────────────
    // Sortie réelle relevée le 2026-11-23 (tracert -d, Windows 11 FR).
    const TRACERT_FR: &str = "Détermination de l'itinéraire vers 8.8.8.8 avec un maximum de 3 sauts.\r\n\r\n  1    <1 ms    <1 ms    <1 ms  192.168.1.254 \r\n  2     3 ms     3 ms     3 ms  194.149.162.202 \r\n  3     *        *        *     Délai d'attente de la demande dépassé.\r\n\r\nItinéraire déterminé.\r\n";

    #[test]
    fn tracert_french_output() {
        let h = parse_tracert(TRACERT_FR);
        assert_eq!(h.len(), 3);
        assert_eq!((h[0].hop, h[0].address.as_str(), h[0].ms), (1, "192.168.1.254", 1.0));
        // L'ancien parseur renvoyait ms = 2 (le numéro du saut)
        assert_eq!((h[1].hop, h[1].address.as_str(), h[1].ms), (2, "194.149.162.202", 3.0));
        assert_eq!((h[2].address.as_str(), h[2].ms), ("*", 0.0));
    }

    #[test]
    fn tracert_english_named_and_unreachable_hops() {
        let h = parse_tracert("Tracing route to x [1.2.3.4]\n  3    15 ms    14 ms    15 ms  router.example.net [1.2.3.4]\n  4     *        *        *     Request timed out.\n  5    20 ms    21 ms    19 ms  2001:db8::1\n  6     *        *        *     Destination host unreachable.\n");
        assert_eq!((h[0].hop, h[0].address.as_str(), h[0].ms), (3, "1.2.3.4", 15.0));
        assert_eq!(h[1].address, "*");
        assert_eq!(h[2].address, "2001:db8::1");
        assert_eq!(h[3].address, "*");
    }
}
