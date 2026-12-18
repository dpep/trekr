module Scored
  def self.boot = nil
end

Rails.application.config.to_prepare do
  Post.include(Scored)
end
