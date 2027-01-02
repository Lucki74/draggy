//! draggy-documents: document export and extraction. Writes docx, xlsx and pptx from Markdown or HTML, and extracts text from Office files and PDFs.
//! The Chromium PDF step is not in this crate.

pub mod html;
mod html_text;
pub mod markdown_html;
pub mod office_style;
pub mod print_page;

pub mod office_docx;
pub mod office_error;
pub mod office_files;
pub mod office_html;
pub mod office_markdown;
mod office_number_format;
pub mod office_pdf;
mod office_pdf_letters;
mod office_pdf_lines;
mod office_pdf_loading;
mod office_pdf_scan;
mod office_pdf_streams;
mod office_pdf_widths;
pub mod office_pptx;
pub mod office_read;
pub mod office_xlsx;
pub mod office_xml;
pub mod office_zip;
pub mod pdf_pages;

mod js;
