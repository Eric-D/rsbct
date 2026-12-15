# Security policy

## Supported versions

Only the latest release receives security fixes.

## Reporting a vulnerability

Please **do not open a public issue**. Use GitHub's private vulnerability reporting instead: in the *Security* tab of the repository, click *Report a vulnerability*.

Include the version (`rsbct --version`), a description of the issue and, if possible, the steps to reproduce it. You should get an answer within a week. Once the fix is released, the advisory is published with credit to the reporter, unless they prefer otherwise.

## Scope

rsbct handles configuration that often contains secrets. Of particular interest:

- a configuration value or a Spring Cloud Config password written to the logs or an error message without `--show-values`;
- a way for a template or a configuration file to read or write files outside the templates and output folders;
- TLS verification bypassed without `--insecure`.
