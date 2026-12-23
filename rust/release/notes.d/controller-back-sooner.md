# Controllers
- **The controller type "Xbox 360 (works without focus)" comes back sooner** when Windows starts its driver late, for example right after the PC woke up. Rubylight now tries again after 3 seconds, then 6, 12 and 30. Before, it always waited 30.
