//! Text recognition with the Vision framework (Korean + English, accurate mode, no language correction).

pub(crate) fn read_text(png: &[u8]) -> Result<Vec<String>, String> {
    use objc2::AnyThread;
    use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
    use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};

    objc2::rc::autoreleasepool(|_| {
        let data = NSData::with_bytes(png);
        let options = NSDictionary::new();
        let handler = VNImageRequestHandler::initWithData_options(VNImageRequestHandler::alloc(), &data, &options);
        let req = VNRecognizeTextRequest::new();
        req.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        req.setRecognitionLanguages(&NSArray::from_retained_slice(&[
            NSString::from_str("ko-KR"),
            NSString::from_str("en-US"),
        ]));
        req.setUsesLanguageCorrection(false);
        let base: &VNRequest = &req;
        handler.performRequests_error(&NSArray::from_slice(&[base])).map_err(|e| e.to_string())?;
        let mut lines = Vec::new();
        if let Some(results) = req.results() {
            for obs in results.iter() {
                if let Some(text) = obs.topCandidates(1).firstObject() {
                    lines.push(text.string().to_string());
                }
            }
        }
        Ok(lines)
    })
}
