module BootPatch
  Rails.application.config.to_prepare { Widget.prepend BootPatch }
end
