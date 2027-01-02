<h1 align="center">Thunderhead</h1>

<p align="center">
  <a href="https://github.com/agiUnderground/thunderhead/blob/master/LICENSE"><img alt="License" src="https://img.shields.io/github/license/agiUnderground/thunderhead.svg?style=flat-square"></a>
  <a href="https://github.com/agiUnderground/thunderhead/tags"><img alt="Release" src="https://img.shields.io/github/v/tag/agiUnderground/thunderhead.svg?style=flat-square"></a>
  <a href="https://github.com/agiUnderground/thunderhead/stargazers"><img alt="Stars" src="https://img.shields.io/github/stars/agiUnderground/thunderhead.svg?style=flat-square"></a>
  <a href="https://github.com/agiUnderground/thunderhead/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/agiUnderground/thunderhead/total.svg?style=flat-square"></a>
</p>

<p align="center">We gonna reach AGI on $100 of Chinese LLM tokens before Anthropic, buckle up.</p>

![](/assets/img/useless-agent-main-v0.4.0.png)

![](/assets/img/useless-agent-main-v0.4.0-2.png)

For full documentation, see [docs/README-FULL.md](docs/README-FULL.md).

> [!CAUTION]  
> * Only use this on a disposable virtual machine.  
> * It can, and most likely will, destroy your system.  
> * The LLM API provider has a realistic ability to inject malicious commands/actions/data into the ingested API responses.  
> * The video is not compressed. If you are connected to a virtual machine in the cloud, be aware of high internet traffic.  
> * The video stream and everything else, except the API queries, are not encrypted. If connecting to a remote machine, use an SSH tunnel with port forwarding.  

**Run:** `docker compose up -d --build` (live-reload stack: backend on `:8080`, frontend on `:3001`; `docker compose down` stops and removes everything).

# Donations

Without your support, I will be unable to continue developing this project, as the sole bottleneck is token pricing.
* Ethereum `0x435d6c084df6Ad32371A59B994ACC11ab71Bc5Ed`
<img src="/assets/img/thunderhead-donations-ethereum-qrcode.png" width="300" height="300">
