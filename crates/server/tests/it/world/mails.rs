//! An SMTP server that keeps what it gets.

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

#[derive(Clone)]
pub struct Mails {
    /// The address and the text of each mail.
    pub kept: Arc<Mutex<Vec<(String, String)>>>,
    mood: watch::Sender<Mood>,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mood {
    Answers,
    /// Accepts the TCP connection and never sends a banner.
    Silent,
    /// Accepts and records the message body, then stalls before returning `250`.
    Slow,
}

impl Mails {
    pub async fn serve() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mails = Self {
            kept: Arc::default(),
            mood: watch::Sender::new(Mood::Answers),
            url: format!("smtp://{}", listener.local_addr().unwrap()),
        };
        let taking = mails.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let mails = taking.clone();
                tokio::spawn(async move { mails.take(client).await });
            }
        });
        mails
    }

    pub fn is(&self, mood: Mood) {
        self.mood.send_replace(mood);
    }

    async fn wait_out(&self, mood: Mood) {
        let mut now = self.mood.subscribe();
        _ = now.wait_for(|now| *now != mood).await;
    }

    async fn take(self, mut client: TcpStream) -> std::io::Result<()> {
        self.wait_out(Mood::Silent).await;
        let (reader, mut writer) = client.split();
        let mut lines = BufReader::new(reader).lines();
        writer.write_all(b"220 test\r\n").await?;
        let mut to = String::new();
        while let Some(line) = lines.next_line().await? {
            if let Some(address) = line.strip_prefix("RCPT TO:<") {
                address.split('>').next().unwrap().clone_into(&mut to);
            }
            if line != "DATA" {
                writer.write_all(b"250 yes\r\n").await?;
                continue;
            }
            writer.write_all(b"354 go on\r\n").await?;
            let mut mail = String::new();
            while let Some(line) = lines.next_line().await?.filter(|line| line != ".") {
                mail.push_str(&line);
                mail.push('\n');
            }
            let (_, text) = mail.split_once("\n\n").unwrap();
            let kept = (to.clone(), text.to_owned());
            self.kept.lock().unwrap().push(kept);
            self.wait_out(Mood::Slow).await;
            writer.write_all(b"250 kept\r\n").await?;
        }
        Ok(())
    }
}
