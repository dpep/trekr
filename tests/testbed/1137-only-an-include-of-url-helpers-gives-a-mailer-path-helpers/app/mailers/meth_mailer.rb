class MethMailer < ActionMailer::Base
  def self.setup
    include Rails.application.routes.url_helpers
  end
end
