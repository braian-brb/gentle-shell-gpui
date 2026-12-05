//! zanagsu: `gentle-shell-gpui ctl state|overlay close`, the client of the
//! running app's control socket (`features::workspace::ctl`).

use std::path::PathBuf;

const USAGE: &str = "usage: gentle-shell-gpui ctl state | overlay close | action NAME | actions | --skill";

const SKILL: &str = "\
gentle-shell-gpui ctl: manejar la app que está corriendo desde un agente, sin teclas ni clics.
Habla por un socket Unix: $GS_CTL_SOCK, si no $XDG_RUNTIME_DIR/gentle-shell-gpui/ctl.sock
(la app lo crea al montar el workspace; el hot reload lo vuelve a crear). Si la app no
contesta: mensaje en stderr y salida 1.
Un JSON por línea en stdout (salvo `actions`), siempre con ok; ok:false trae error y sale 1:
  gentle-shell-gpui ctl state           {ok, overlay, spaces, active}: overlay es el panel
                                        abierto (onboarding, welcome, palette, settings,
                                        sessions, providers, explorer, review, ...) o null;
                                        spaces los nombres de los espacios, active el índice
  gentle-shell-gpui ctl overlay close   cierra el overlay abierto: {ok, closed} (closed null
                                        si no había ninguno)
  gentle-shell-gpui ctl action NOMBRE   arma la acción GPUI por nombre (como una entrada del
                                        keymap) y la despacha en el elemento con foco de la
                                        ventana: {ok, action}; nombre desconocido: ok:false y
                                        error. Se encola: el efecto se ve con el state siguiente
  gentle-shell-gpui ctl actions         los nombres de las acciones registradas, uno por línea
                                        (ordenados; filtrar con grep)
  gentle-shell-gpui ctl --skill         esta ayuda
Ejemplos:
  ver qué overlay está abierto:
    gentle-shell-gpui ctl state | jq -r .overlay
  cerrar el onboarding (o el welcome) al arrancar:
    [ \"$(gentle-shell-gpui ctl state | jq -r .overlay)\" = onboarding ] && gentle-shell-gpui ctl overlay close
  disparar una acción (pestaña nueva) y comprobarla:
    gentle-shell-gpui ctl actions | grep -i tab
    gentle-shell-gpui ctl action workspace::NewTab && gentle-shell-gpui ctl state
  otra instancia (pruebas): GS_CTL_SOCK=/tmp/gs-test.sock gentle-shell-gpui ctl state
Salida: 0 ok, 1 ok:false o la app no contesta, 2 uso.";

/// `$GS_CTL_SOCK`, else `$XDG_RUNTIME_DIR/gentle-shell-gpui/ctl.sock`.
pub fn socket_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("GS_CTL_SOCK").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("gentle-shell-gpui").join("ctl.sock"))
}

pub fn run(args: Vec<String>) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let request = match args.as_slice() {
        ["state"] => serde_json::json!({ "cmd": "state" }),
        ["overlay", "close"] => serde_json::json!({ "cmd": "overlay.close" }),
        ["action", name] => serde_json::json!({ "cmd": "action", "name": name }),
        ["actions"] => serde_json::json!({ "cmd": "actions" }),
        ["--skill"] => {
            println!("{SKILL}");
            return 0;
        }
        ["-h" | "--help"] | [] => {
            println!("{USAGE}");
            return if args.is_empty() { 2 } else { 0 };
        }
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    let Some(path) = socket_path() else {
        eprintln!("gentle-shell-gpui ctl: no $XDG_RUNTIME_DIR");
        return 1;
    };
    match send(&path, &request.to_string()) {
        Ok(reply) => {
            let value = serde_json::from_str::<serde_json::Value>(&reply).ok();
            let ok = value
                .as_ref()
                .and_then(|v| v["ok"].as_bool())
                .unwrap_or(false);
            match value.as_ref().and_then(|v| v["actions"].as_array()) {
                Some(names) if ok => {
                    for name in names.iter().filter_map(|n| n.as_str()) {
                        println!("{name}");
                    }
                }
                _ => println!("{reply}"),
            }
            if ok { 0 } else { 1 }
        }
        Err(error) => {
            eprintln!(
                "gentle-shell-gpui ctl: the app doesn't answer on {} ({error}); is it running?",
                path.display()
            );
            1
        }
    }
}

#[cfg(unix)]
fn send(path: &std::path::Path, line: &str) -> std::io::Result<String> {
    use std::io::{BufRead as _, BufReader, Write as _};
    let stream = std::os::unix::net::UnixStream::connect(path)?;
    let timeout = Some(std::time::Duration::from_secs(5));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    (&stream).write_all(format!("{line}\n").as_bytes())?;
    let mut reply = String::new();
    BufReader::new(&stream).read_line(&mut reply)?;
    if reply.trim().is_empty() {
        return Err(std::io::Error::other("empty reply"));
    }
    Ok(reply.trim_end().to_string())
}

#[cfg(not(unix))]
fn send(_: &std::path::Path, _: &str) -> std::io::Result<String> {
    Err(std::io::Error::other("ctl needs a Unix socket"))
}
