class ApplicationController < ActionController::Base
  helper_method :home_path

  def home_path = posts_path

  def index = nil
end
