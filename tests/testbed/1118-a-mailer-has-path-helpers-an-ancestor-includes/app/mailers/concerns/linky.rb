module Linky
  extend ActiveSupport::Concern
  include Rails.application.routes.url_helpers
end
