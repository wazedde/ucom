use std::str::FromStr;

use chrono::{DateTime, Utc};
use quick_xml::DeError;
use serde::Deserialize;

use crate::nunit;
use crate::nunit::{TestResult, TestStats};

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename = "test-run")]
pub struct TestRun {
    #[serde(rename = "@id")]
    id: i32,

    #[serde(rename = "@testcasecount")]
    test_case_count: i32,

    #[serde(rename = "@result")]
    result: String,

    #[serde(rename = "@total")]
    total: i32,

    #[serde(rename = "@passed")]
    passed: i32,

    #[serde(rename = "@failed")]
    failed: i32,

    #[serde(rename = "@inconclusive")]
    inconclusive: i32,

    #[serde(rename = "@skipped")]
    skipped: i32,

    #[serde(rename = "@asserts")]
    asserts: i32,

    #[serde(rename = "@engine-version")]
    engine_version: String,

    #[serde(rename = "@clr-version")]
    clr_version: String,

    #[serde(rename = "@start-time")]
    start_time: DateTime<Utc>,

    #[serde(rename = "@end-time")]
    end_time: DateTime<Utc>,

    #[serde(rename = "@duration")]
    duration: f64,

    #[serde(rename = "$value")]
    elements: Vec<TestRunElement>,
}

impl TestRun {
    /// The overall result. Unlike tests and suites, which have a separate `label` attribute,
    /// the run writes the label after a colon, as in `Skipped:Ignored`; it is ignored here.
    pub fn test_result(&self) -> TestResult {
        let result = self
            .result
            .split_once(':')
            .map_or(self.result.as_str(), |(r, _)| r);
        result.into()
    }

    pub fn stats(&self) -> TestStats {
        TestStats {
            id: self.id,
            test_case_count: self.test_case_count,
            result: self.test_result(),
            total: self.total,
            passed: self.passed,
            failed: self.failed,
            inconclusive: self.inconclusive,
            skipped: self.skipped,
            asserts: self.asserts,
            start_time: self.start_time,
            end_time: self.end_time,
            duration: self.duration,
        }
    }

    pub fn collect_test_cases(&self) -> Vec<nunit::TestCase> {
        let mut cases = Vec::new();
        for element in &self.elements {
            if let TestRunElement::TestSuite(ts) = element {
                ts.add_test_cases_to(&[], "", &mut cases);
            }
        }
        cases
    }

    /// The failures of suites that their test cases do not report.
    pub fn collect_suite_failures(&self) -> Vec<nunit::SuiteFailure> {
        let mut failures = Vec::new();
        for element in &self.elements {
            if let TestRunElement::TestSuite(ts) = element {
                ts.add_failures_to(&mut failures);
            }
        }
        failures
    }
}

impl FromStr for TestRun {
    type Err = DeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        quick_xml::de::from_str::<Self>(s)
    }
}

#[derive(Debug, Deserialize, PartialEq)]
enum TestRunElement {
    #[serde(rename = "test-suite")]
    TestSuite(Box<TestSuite>),

    /// Any other element, such as `command-line` or `filter` from other NUnit runners.
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize, PartialEq)]
struct TestSuite {
    #[serde(rename = "@type")]
    r#type: String,

    #[serde(rename = "@id")]
    id: i32,

    #[serde(rename = "@name")]
    name: String,

    #[serde(rename = "@fullname")]
    full_name: String,

    #[serde(rename = "@classname", default)]
    class_name: String,

    #[serde(rename = "@testcasecount")]
    test_case_count: i32,

    #[serde(rename = "@runstate")]
    run_state: String,

    #[serde(rename = "@result")]
    result: String,

    #[serde(rename = "@label", default)]
    label: String,

    #[serde(rename = "@site", default)]
    site: String,

    #[serde(rename = "@start-time")]
    start_time: DateTime<Utc>,

    #[serde(rename = "@end-time")]
    end_time: DateTime<Utc>,

    #[serde(rename = "@duration")]
    duration: f64,

    #[serde(rename = "@total")]
    total: i32,

    #[serde(rename = "@passed")]
    passed: i32,

    #[serde(rename = "@failed")]
    failed: i32,

    #[serde(rename = "@inconclusive")]
    inconclusive: i32,

    #[serde(rename = "@skipped")]
    skipped: i32,

    #[serde(rename = "@asserts")]
    asserts: i32,

    #[serde(rename = "$value")]
    elements: Vec<TestSuiteElement>,
}

/// The children of a `test-suite` that ucom reads. Anything else is skipped: output and reason elements, text, and elements from newer NUnit versions.
#[derive(Debug, Deserialize, PartialEq)]
enum TestSuiteElement {
    #[serde(rename = "test-suite")]
    TestSuite(Box<TestSuite>),

    #[serde(rename = "test-case")]
    TestCase(Box<TestCase>),

    #[serde(rename = "failure")]
    Failure(Failure),

    #[serde(rename = "properties")]
    Properties(Properties),

    #[serde(other)]
    Other,
}

/// The properties of a test or suite. A name can occur more than once.
#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Properties {
    #[serde(rename = "property", default)]
    properties: Vec<Property>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Property {
    #[serde(rename = "@name", default)]
    name: String,

    #[serde(rename = "@value", default)]
    value: String,
}

impl Properties {
    fn categories(&self) -> Vec<String> {
        self.properties
            .iter()
            .filter(|p| p.name == "Category")
            .map(|p| p.value.clone())
            .collect()
    }
}

/// Why a test was skipped or ignored, for example the message of `[Ignore]`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Reason {
    #[serde(rename = "message")]
    message: Option<TextElement>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct TextElement {
    /// Empty for an empty element such as `<message />`.
    #[serde(rename = "$value", default)]
    text: String,
}

/// The text of an optional element, or an empty string.
fn text_of(element: Option<&TextElement>) -> String {
    element.map_or_default(|e| e.text.clone())
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename = "test-case")]
struct TestCase {
    #[serde(rename = "@id")]
    id: i32,

    #[serde(rename = "@name")]
    name: String,

    #[serde(rename = "@fullname")]
    full_name: String,

    #[serde(rename = "@methodname")]
    method_name: String,

    #[serde(rename = "@classname")]
    class_name: String,

    #[serde(rename = "@runstate")]
    run_state: String,

    #[serde(rename = "@seed")]
    seed: i32,

    #[serde(rename = "@result")]
    result: String,

    #[serde(rename = "@label", default)]
    label: String,

    #[serde(rename = "@site", default)]
    site: String,

    #[serde(rename = "@start-time")]
    start_time: DateTime<Utc>,

    #[serde(rename = "@end-time")]
    end_time: DateTime<Utc>,

    #[serde(rename = "@duration")]
    duration: f64,

    #[serde(rename = "$value")]
    elements: Vec<TestCaseElement>,
}

impl TestCase {
    fn text(&self) -> Option<String> {
        self.elements.iter().find_map(|e| match e {
            TestCaseElement::Text(s) => Some(s.clone()),
            _ => None,
        })
    }
    fn failure(&self) -> Option<&Failure> {
        self.elements.iter().find_map(|e| match e {
            TestCaseElement::Failure(f) => Some(f),
            _ => None,
        })
    }
    fn categories(&self) -> Vec<String> {
        self.elements
            .iter()
            .flat_map(|e| match e {
                TestCaseElement::Properties(p) => p.categories(),
                _ => Vec::new(),
            })
            .collect()
    }
    fn reason(&self) -> Option<&Reason> {
        self.elements.iter().find_map(|e| match e {
            TestCaseElement::Reason(r) => Some(r),
            _ => None,
        })
    }
}

impl TestSuite {
    /// Adds the test cases in the suite, with what they get from the suites they are in: the
    /// categories of those this one is in (`inherited`) and its own, and the name of the assembly,
    /// which is `assembly` unless this is the suite of one.
    fn add_test_cases_to(
        &self,
        inherited: &[String],
        assembly: &str,
        test_cases: &mut Vec<nunit::TestCase>,
    ) {
        let assembly = if self.r#type == "Assembly" {
            self.name.strip_suffix(".dll").unwrap_or(&self.name)
        } else {
            assembly
        };
        let mut categories = inherited.to_vec();
        categories.extend(self.elements.iter().flat_map(|e| match e {
            TestSuiteElement::Properties(p) => p.categories(),
            _ => Vec::new(),
        }));

        for element in &self.elements {
            match element {
                TestSuiteElement::TestCase(tc) => {
                    let mut tc: nunit::TestCase = tc.as_ref().into();
                    tc.categories.extend_from_slice(&categories);
                    tc.categories.sort_unstable();
                    tc.categories.dedup();
                    assembly.clone_into(&mut tc.assembly);
                    test_cases.push(tc);
                }
                TestSuiteElement::TestSuite(ts) => {
                    ts.add_test_cases_to(&categories, assembly, test_cases);
                }
                _ => { /* Ignore other elements */ }
            }
        }
    }

    /// Whether the suite failed in a way that its test cases do not report. Its site is `Child` if
    /// a test or suite in it failed, and `Parent` if the suite it is in failed; a failed
    /// `[OneTimeSetUp]` (`SetUp`) also fails each test case, with the same message.
    fn failed_itself(&self) -> bool {
        TestResult::from(self.result.as_str()) == TestResult::Failed
            && match self.site.as_str() {
                "TearDown" => true,
                "Child" | "Parent" => false,
                _ => self.failed == 0,
            }
    }

    fn add_failures_to(&self, failures: &mut Vec<nunit::SuiteFailure>) {
        let failed_itself = self.failed_itself();
        for element in &self.elements {
            match element {
                TestSuiteElement::TestSuite(ts) => ts.add_failures_to(failures),
                TestSuiteElement::Failure(f) if failed_itself => {
                    failures.push(nunit::SuiteFailure {
                        full_name: self.full_name.clone(),
                        site: self.site.clone(),
                        message: text_of(f.message.as_ref()),
                    });
                }
                _ => {}
            }
        }
    }
}

impl From<&TestCase> for nunit::TestCase {
    fn from(value: &TestCase) -> Self {
        let failure = value.failure();
        Self {
            id: value.id,
            name: value.name.clone(),
            full_name: value.full_name.clone(),
            run_state: value.run_state.clone(),
            result: value.result.as_str().into(),
            duration: value.duration,
            start_time: value.start_time,
            end_time: value.end_time,
            text: value.text().unwrap_or_default(),
            failure_message: text_of(failure.and_then(|f| f.message.as_ref())),
            failure_stack_trace: text_of(failure.and_then(|f| f.stack_trace.as_ref())),
            failure_text: failure.map_or_default(|f| f.text.clone()),
            skip_reason: text_of(value.reason().and_then(|r| r.message.as_ref())),
            categories: value.categories(),
            // Not in the element itself; its suites add it.
            assembly: String::new(),
        }
    }
}

/// The children of a `test-case` that ucom reads. Anything else is skipped: output, and elements from newer NUnit versions such as `assertions` and `attachments`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
enum TestCaseElement {
    #[serde(rename = "failure")]
    Failure(Failure),

    #[serde(rename = "reason")]
    Reason(Reason),

    #[serde(rename = "properties")]
    Properties(Properties),

    #[serde(rename = "$text")]
    Text(String),

    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
struct Failure {
    #[serde(rename = "message")]
    message: Option<TextElement>,

    #[serde(rename = "stack-trace")]
    stack_trace: Option<TextElement>,

    #[serde(rename = "$text", default)]
    text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_message_is_accepted() {
        for xml in [
            "<reason><message /></reason>",
            "<reason><message></message></reason>",
            "<reason><message><![CDATA[]]></message></reason>",
        ] {
            let reason: Reason = quick_xml::de::from_str(xml).unwrap();
            assert_eq!(text_of(reason.message.as_ref()), "", "{xml}");
        }
    }

    /// Elements ucom does not read, including ones from newer NUnit versions, are skipped
    /// at every level.
    #[test]
    fn unknown_elements_are_skipped() {
        let xml = r#"
            <test-run id="1" testcasecount="1" result="Skipped:Ignored" total="1" passed="0"
                failed="0" inconclusive="0" skipped="1" asserts="0" engine-version="3.5.0.0"
                clr-version="4.0" start-time="2026-11-15 19:00:00Z"
                end-time="2026-11-15 19:00:01Z" duration="1">
              <command-line>unity -runTests</command-line>
              <test-suite type="TestFixture" id="2" name="Fixture" fullname="Fixture"
                  testcasecount="1" runstate="Runnable" result="Skipped"
                  start-time="2026-11-15 19:00:00Z" end-time="2026-11-15 19:00:01Z"
                  duration="1" total="1" passed="0" failed="0" inconclusive="0" skipped="1"
                  asserts="0">
                <properties>
                  <property name="_PID" value="1" />
                  <property name="Category" value="OnFixture" />
                  <property name="Category" value="Slow" />
                </properties>
                <reason><message>Child ignored</message></reason>
                <attachments><attachment><filePath>a.png</filePath></attachment></attachments>
                <test-case id="3" name="Case" fullname="Fixture.Case" methodname="Case"
                    classname="Fixture" runstate="Ignored" seed="1" result="Skipped"
                    start-time="2026-11-15 19:00:00Z" end-time="2026-11-15 19:00:01Z"
                    duration="0">
                  <properties>
                    <property name="Category" value="Slow"></property>
                    <property name="Category" value="OnTest" />
                  </properties>
                  <reason><message>Ignored on purpose</message></reason>
                  <assertions><assertion result="Warning"><message>Careful</message></assertion></assertions>
                  <output>Some output</output>
                </test-case>
              </test-suite>
            </test-run>"#;

        let run: TestRun = xml.parse().unwrap();
        assert_eq!(run.test_result(), TestResult::Skipped);
        let cases = run.collect_test_cases();
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0].result, TestResult::Skipped);
        assert_eq!(cases[0].skip_reason, "Ignored on purpose");
        // Its own categories and those of its fixture.
        assert_eq!(cases[0].categories, ["OnFixture", "OnTest", "Slow"]);
    }

    /// As Unity 2021.3 reports a fixture whose `[OneTimeSetUp]` throws, and one whose
    /// `[OneTimeTearDown]` does.
    #[test]
    fn only_suite_failures_that_no_test_reports_are_collected() {
        let time =
            r#"start-time="2026-12-08 09:58:05Z" end-time="2026-12-08 09:58:05Z" duration="0""#;
        let suite = |name: &str, site: &str, failed: i32, message: &str, children: &str| {
            format!(
                r#"<test-suite type="TestFixture" id="1" name="{name}" fullname="N.{name}"
                    testcasecount="1" runstate="Runnable" result="Failed" site="{site}" {time}
                    total="1" passed="0" failed="{failed}" inconclusive="0" skipped="0" asserts="0">
                  <properties />
                  <failure><message><![CDATA[{message}]]></message></failure>
                  {children}
                </test-suite>"#
            )
        };
        let case = format!(
            r#"<test-case id="3" name="A" fullname="N.SetUpThrows.A" methodname="A"
                classname="N.SetUpThrows" runstate="Runnable" seed="1" result="Failed"
                site="Parent" {time}>
              <properties />
              <failure><message>OneTimeSetUp: setup broke</message></failure>
            </test-case>"#
        );
        let set_up = suite("SetUpThrows", "SetUp", 1, "setup broke", &case);
        let tear_down = suite("TearDownThrows", "TearDown", 0, "TearDown : broke", "");
        let root = suite("All", "Child", 1, "child errors", &(set_up + &tear_down));
        let xml = format!(
            r#"<test-run id="2" testcasecount="1" result="Failed(Child)" total="1" passed="0"
                failed="1" inconclusive="0" skipped="0" asserts="0" engine-version="3.5.0.0"
                clr-version="4.0" {time}>{root}</test-run>"#
        );

        let run: TestRun = xml.parse().unwrap();
        assert_eq!(
            run.collect_suite_failures(),
            [nunit::SuiteFailure {
                full_name: "N.TearDownThrows".to_owned(),
                site: "TearDown".to_owned(),
                message: "TearDown : broke".to_owned(),
            }]
        );
    }

    #[test]
    fn empty_properties_are_accepted() {
        let xml = include_str!("test_data/empty-properties.xml");
        xml.parse::<TestRun>().unwrap();
    }
}
