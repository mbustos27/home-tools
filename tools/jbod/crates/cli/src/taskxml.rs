//! The task file for `jbod schedule --xml`. It lives here and not in the pure core because it is a whole document of markup, and the core's boundary test reads identifiers.
use jbod_core::schedule::WATCH_ARGS;

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// One task with both triggers and the setting `schtasks /create /sc` cannot set: run a missed start as soon as the PC is back (`StartWhenAvailable`). For `schtasks /create /tn NAME /xml FILE`.
pub fn task_xml(exe: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Checks the drives, keeps their storage events in drops.jsonl and writes heartbeat.json and attention.md, all in the .jbod-suite folder. Reads, never changes a drive.</Description>
  </RegistrationInfo>
  <Triggers>
    <TimeTrigger>
      <Repetition>
        <Interval>PT4H</Interval>
        <StopAtDurationEnd>false</StopAtDurationEnd>
      </Repetition>
      <StartBoundary>2026-01-01T00:00:00</StartBoundary>
      <Enabled>true</Enabled>
    </TimeTrigger>
    <LogonTrigger>
      <Delay>PT1M</Delay>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <AllowHardTerminate>true</AllowHardTerminate>
    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>
    <Enabled>true</Enabled>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{}</Command>
      <Arguments>{WATCH_ARGS}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        xml_escape(exe)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_file_runs_as_the_person_catches_up_and_escapes_the_path() {
        let xml = task_xml(r"C:\R&D\<jbod>.exe");
        assert!(
            xml.contains("<StartWhenAvailable>true</StartWhenAvailable>")
                && xml.contains("<RunLevel>LeastPrivilege</RunLevel>")
                && xml.contains("<LogonType>InteractiveToken</LogonType>")
        );
        assert!(xml.contains("<Interval>PT4H</Interval>") && xml.contains("<Delay>PT1M</Delay>"));
        assert!(xml.contains(r"<Command>C:\R&amp;D\&lt;jbod&gt;.exe</Command>") && xml.contains("<Arguments>watch --scheduled</Arguments>"), "{xml}");
        let low = xml.to_lowercase();
        assert!(!low.contains("system") && !low.contains("highestavailable") && !low.contains("<userid>"), "{xml}");
    }
}
