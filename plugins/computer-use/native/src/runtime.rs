use crate::protocol;
use objc2::{class, msg_send, runtime::AnyObject};
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
};

#[derive(Clone)]
pub struct MainThread {
    instance: String,
}

extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

extern "C" fn invoke(context: *mut c_void) {
    let work = unsafe { Box::from_raw(context.cast::<Box<dyn FnOnce() + Send>>()) };
    objc2::rc::autoreleasepool(|_| work());
}

impl MainThread {
    pub fn run_on_main_thread(&self, work: impl FnOnce() + Send + 'static) -> Result<(), String> {
        let work: Box<Box<dyn FnOnce() + Send>> = Box::new(Box::new(work));
        unsafe {
            dispatch_async_f(
                &raw const _dispatch_main_q,
                Box::into_raw(work).cast(),
                invoke,
            )
        };
        Ok(())
    }

    pub fn owns_observation(&self, id: &str) -> bool {
        id.rsplit_once('-').is_some_and(|(prefix, _)| {
            prefix.strip_prefix("computer-") == Some(self.instance.as_str())
        })
    }

    pub fn resource_id(&self) -> String {
        protocol::resource_id(&self.instance)
    }
}

pub fn run() -> Result<(), String> {
    let arguments: Vec<_> = std::env::args().collect();
    let launch = protocol::launch_arguments(&arguments)?;
    // Keep the launch path valid during stream shutdown even if the Host exits first.
    // The Host takes an exclusive lock on this executable before replacing its App.
    let image = std::env::current_exe()
        .and_then(std::fs::File::open)
        .map_err(|error| format!("open running Computer Use image: {error}"))?;
    fs2::FileExt::try_lock_shared(&image)
        .map_err(|error| format!("lock running Computer Use image: {error}"))?;
    let mut stream =
        TcpStream::connect_timeout(&launch.endpoint, std::time::Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
    let preview_listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let preview_endpoint = preview_listener
        .local_addr()
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(std::time::Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    writeln!(
        stream,
        "{}",
        json!({"token":launch.token,"pid":std::process::id(),"previewEndpoint":preview_endpoint.to_string(),"observationContract":"ax-default"})
    )
    .map_err(|e| e.to_string())?;
    let host = launch.host;
    let preview_host = host.clone();
    let preview_token = launch.token;
    std::thread::spawn(move || serve_previews(preview_listener, &preview_host, &preview_token));
    let gui = MainThread {
        instance: protocol::instance_name()?,
    };
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let _: bool = msg_send![app, setActivationPolicy:1_isize];
        let tick = block2::RcBlock::new(|_: *mut AnyObject| crate::indicator::refresh());
        let _: *mut AnyObject = msg_send![class!(NSTimer), scheduledTimerWithTimeInterval:0.1_f64, repeats:true, block:&*tick];
        std::thread::spawn(move || {
            let result = serve(&gui, &host, &mut stream);
            if let Err(error) = result {
                eprintln!("computer_use_connection_closed: {error}");
            }
            if let Err(error) =
                crate::sharing::request(json!({"operation":"shutdown"}), &Value::Null)
            {
                eprintln!("computer_sharing_cleanup_failed: {error}");
            }
            // The owning Host's connection is the component's lifetime. No orphan daemon.
            let _ = gui.run_on_main_thread(|| {
                let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
                let _: () = msg_send![app, terminate:std::ptr::null::<AnyObject>()];
            });
        });
        let _: () = msg_send![app, run];
    }
    Ok(())
}

fn serve_previews(listener: TcpListener, host: &str, token: &str) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { break };
        let response = (|| -> Result<Value, String> {
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                .map_err(|error| error.to_string())?;
            stream
                .set_write_timeout(Some(std::time::Duration::from_secs(2)))
                .map_err(|error| error.to_string())?;
            let mut request = String::new();
            BufReader::new(stream.try_clone().map_err(|error| error.to_string())?)
                .read_line(&mut request)
                .map_err(|error| error.to_string())?;
            let request: Value =
                serde_json::from_str(&request).map_err(|error| error.to_string())?;
            if request["token"] != token
                || !crate::protocol::binding_matches(&request["binding"], host)
            {
                return Err("computer_preview_binding_mismatch".into());
            }
            if request["input"]["action"] != "computer:preview" {
                return Err("computer_preview_action_invalid".into());
            }
            crate::driver::preview(&request["binding"], &request["input"])
        })();
        let response = match response {
            Ok(data) => json!({"ok":true,"data":data}),
            Err(message) => json!({"ok":false,"message":message}),
        };
        if let Err(error) = writeln!(stream, "{response}") {
            eprintln!("computer_preview_write_failed: {error}");
        }
    }
}

fn serve(gui: &MainThread, host: &str, stream: &mut TcpStream) -> Result<(), String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Ok(());
        }
        let request: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        let binding = &request["binding"];
        let bound = crate::protocol::binding_matches(binding, host);
        let result = if !bound {
            Err("computer_host_binding_mismatch".into())
        } else {
            crate::driver::execute(gui, binding, &request["input"])
        };
        let response = match result {
            Ok(data) => {
                json!({"ok":true,"data":crate::observation_output::for_host(data, &request["input"], &gui.instance)})
            }
            Err(message) => {
                let sck = crate::sharing::take_failure();
                let recovery = if sck.is_some()
                    || request["input"]["action"] == "computer:capture"
                    || request["input"]["observationType"] == "pixels"
                {
                    "Inspect the executor PID, screen recording preflight and the reported capture stage. A preflight is not proof that this capture succeeded. Do not retry unchanged or substitute a preview."
                } else {
                    "Inspect the reported stage and original error. For stale input observe the exact window again. Executor permissions do not prove target AX availability."
                };
                let mut native = match crate::driver::status() {
                    Ok(status) => status,
                    Err(error) => json!({"statusError":error}),
                };
                if bound {
                    native["hasBoundObservation"] = json!(crate::driver::owns_observation(binding));
                }
                native["sharing"] = match crate::sharing::status(binding) {
                    Ok(status) => status,
                    Err(error) => json!({"statusError":error}),
                };
                let failure = json!({"ok":false,"message":message,"diagnostics":{
                    "phase":request["input"]["action"],"native":native,
                    "target":if bound {crate::driver::diagnostics(gui)} else {json!({})},
                    "screenCaptureKit":sck,"recovery":recovery}});
                // Only a bound Host invocation owns an archive directory.
                crate::observation_output::failure_for_host(
                    failure,
                    if bound {
                        &request["input"]
                    } else {
                        &Value::Null
                    },
                    &gui.instance,
                )
            }
        };
        writeln!(stream, "{response}").map_err(|e| e.to_string())?;
    }
}
