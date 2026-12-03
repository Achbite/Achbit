use achbit_host_connection::development_service::ServiceLaunch;
use achbit_host_connection::process::{spawn_owned_host_process, OwnedHostProcess};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs::OpenOptions,
    path::PathBuf,
    process::{Command, Stdio},
};

pub(super) struct DevelopmentService {
    process: OwnedHostProcess,
    launch: Option<ServiceLaunch>,
    stopped: bool,
    pub(super) description: Value,
}

impl DevelopmentService {
    fn status(&mut self) -> Result<Value, String> {
        if let Some(status) = self
            .process
            .child
            .try_wait()
            .map_err(|error| error.to_string())?
        {
            self.description["status"] = json!("exited");
            self.description["exitCode"] = json!(status.code());
            self.stop()?;
        }
        Ok(self.description.clone())
    }

    pub(super) fn stop(&mut self) -> Result<(), String> {
        if !self.stopped {
            #[cfg(unix)]
            achbit_host_connection::process::terminate_owned_process_tree_checked(
                &mut self.process,
            )
            .map_err(|error| error.to_string())?;
            #[cfg(windows)]
            achbit_host_connection::process::terminate_owned_process_tree_until(
                &mut self.process,
                std::time::Instant::now() + std::time::Duration::from_secs(2),
            )
            .map_err(|error| error.to_string())?;
            self.stopped = true;
        }
        if let Some(launch) = &self.launch {
            #[cfg(unix)]
            {
                // A signal delivered to a descendant can precede its final
                // exit by a scheduler turn, even after the leader was reaped.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                while achbit_host_connection::development_service::process_group_busy(
                    self.process.process_group_id,
                )
                .map_err(|error| error.to_string())?
                {
                    if std::time::Instant::now() >= deadline {
                        return Err("Development service process group has not exited.".into());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
            launch.finish().map_err(|error| error.to_string())?;
            self.launch.take();
        }
        Ok(())
    }
}

impl Drop for DevelopmentService {
    fn drop(&mut self) {
        if let Err(error) = self.stop() {
            eprintln!("Development service cleanup failed: {error}");
        }
    }
}

pub(super) fn execute(
    services: &mut HashMap<String, DevelopmentService>,
    directory: PathBuf,
    session_id: Option<&str>,
    input: &Value,
) -> Result<Value, String> {
    let action = super::string(input, "action")?;
    if action == "serviceStart" {
        let executable = super::string(input, "command")?;
        let root = PathBuf::from(super::string(input, "directory")?)
            .canonicalize()
            .map_err(|error| format!("Development directory: {error}"))?;
        if !root.is_dir() {
            return Err("Development directory is not a directory.".into());
        }
        let url = super::page_url(input)?;
        if !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) {
            return Err("An owned development service requires a loopback URL.".into());
        }
        // The project command owns listener admission. A Docker port forward can
        // accept TCP before any server exists, so a connection cannot prove an owner.
        let args = match input.get("args") {
            None => Vec::new(),
            Some(value) => value
                .as_array()
                .ok_or("args must be an array of strings")?
                .iter()
                .map(|value| value.as_str().ok_or("args must be an array of strings"))
                .collect::<Result<Vec<_>, _>>()?,
        };
        let id = format!(
            "development-{}",
            super::PAGE_SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
        let log_path = directory.join(format!("{id}.log"));
        let log = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&log_path)
            .map_err(|error| error.to_string())?;
        let mut command = Command::new(executable);
        command
            .args(&args)
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|error| error.to_string())?)
            .stderr(log);
        let launch = session_id
            .map(|_| ServiceLaunch::begin(&directory, &id))
            .transpose()
            .map_err(|error| format!("Development service ownership: {error}"))?;
        let process = match spawn_owned_host_process(&mut command) {
            Ok(process) => process,
            Err(error) => {
                // On Unix the spawn helper returns an OS error only when exec
                // failed. A later group-identity failure keeps its marker.
                #[cfg(unix)]
                let never_started = error.raw_os_error().is_some();
                #[cfg(windows)]
                let never_started = error.kind() == std::io::ErrorKind::NotFound;
                if let Some(launch) = launch.filter(|_| never_started) {
                    launch.finish().map_err(|failure| {
                        format!("Development service start failed: {error}; ownership: {failure}")
                    })?;
                }
                return Err(format!("Development service start failed: {error}"));
            }
        };
        let description = json!({"serviceId":id,"owner":"host","sessionId":session_id,"url":url.as_str(),
            "directory":root,"command":executable,"args":args,"pid":process.child.id(),"status":"started","logPath":log_path});
        let mut service = DevelopmentService {
            process,
            launch,
            stopped: false,
            description: description.clone(),
        };
        if let Some(launch) = &mut service.launch {
            if let Err(error) = launch.started(&service.process) {
                if let Err(stop_error) = service.stop() {
                    services.insert(id.clone(), service);
                    return Err(format!(
                        "Recording service {id}: {error}; stopping: {stop_error}"
                    ));
                }
                return Err(format!("Recording service {id}: {error}"));
            }
        }
        services.insert(id, service);
        return Ok(description);
    }
    if action == "serviceList" {
        let mut rows = Vec::new();
        for service in services.values_mut() {
            if session_id.is_none() || service.description["sessionId"].as_str() == session_id {
                rows.push(service.status()?);
            }
        }
        return Ok(json!({"services":rows}));
    }
    let id = super::string(input, "serviceId")?;
    let service = services
        .get_mut(id)
        .ok_or("Development service is not owned by this Host.")?;
    if session_id.is_some() && service.description["sessionId"].as_str() != session_id {
        return Err("native_browser_service_session_mismatch".into());
    }
    if action == "serviceStatus" {
        return service.status();
    }
    if action != "serviceStop" {
        return Err("Unsupported development service action.".into());
    }
    service.stop()?;
    services.remove(id);
    Ok(json!({"serviceId":id,"status":"stopped","owner":"host"}))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn development_server_owns_its_session_until_stopped() {
        let temp = tempfile::tempdir().unwrap();
        let store = achbit_host_connection::development_service::session_directory(
            temp.path(),
            "session:A",
        );
        let directory = store.join("test-host");
        let mut services = HashMap::new();
        let start = json!({"action":"serviceStart", "command":"/bin/sleep", "args":["60"],
            "url":"http://127.0.0.1:8192", "directory":temp.path()});
        let row = execute(&mut services, directory.clone(), Some("session:A"), &start).unwrap();
        assert!(PathBuf::from(row["logPath"].as_str().unwrap()).starts_with(&store));
        assert!(achbit_host_connection::development_service::busy(&store).unwrap());
        let stop = json!({"action":"serviceStop","serviceId":row["serviceId"]});
        assert!(execute(&mut services, directory.clone(), Some("session:B"), &stop).is_err());
        execute(&mut services, directory, Some("session:A"), &stop).unwrap();
        assert!(!achbit_host_connection::development_service::busy(&store).unwrap());
        assert!(services.is_empty());
    }
}
