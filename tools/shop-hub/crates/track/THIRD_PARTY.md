# Third-party material in shop_track

## tracking_number_data

The tracking-number formats, check-digit rules, test numbers and the S10 country table in
`src/detect.rs` and `src/s10_countries.rs` are ported from **tracking_number_data** by Jeff Keen:

- Repository: https://github.com/jkeen/tracking_number_data
- Files used: `couriers/ups.json`, `usps.json`, `fedex.json`, `dhl.json`, `amazon.json`,
  `ontrac.json`, `lasership.json`, `s10.json`
- Upstream commit: `03af203a4eb34981fa79b9670b20ab7945a96f2d` (2026-09-02), read 2026-11-17

Changes in the port: patterns are matched on the normalised number (no `\s*` between characters),
anchored, and the look-aheads are rewritten as explicit alternatives and length rules because
Rust's `regex` crate has no look-around (see the notes at the top of `src/detect.rs`). Tracking
page templates were updated to the carriers' current https pages.

Licence of that material:

```
MIT License

Copyright (c) 2017 Jeff Keen

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Not from tracking_number_data

- UPS Mail Innovations format (`MI` + 6-digit customer number + shipper-assigned characters):
  from UPS's own tracking-support page describing the Mail Innovations Compliant Parcel ID.
- API request and answer shapes: from each service's public documentation (named in each client
  module). No code was copied.
